//! The icon in the macOS menu bar: an `NSStatusItem` and its `NSMenu`; and the application menu,
//! the first menu of `NSApp.mainMenu`. Built and changed from the main thread. All of the menu
//! bar's `unsafe` is here. Also whether the app's window can be seen ([`window_seen`]), which Rune
//! does not tell (minimized and covered windows count as shown there).

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2::runtime::Sel;
use objc2_app_kit::{NSApplication, NSPanel, NSWindowOcclusionState, NSWindowStyleMask, NSBitmapImageRep, NSColor, NSEventModifierFlags, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{NSData, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer};

use crate::{AppChoice, AppLine, Choice, Key, Standard, State, Icon, Line, app_menu, menu, duration_text};

const CHOICES: [Choice; 4] = [Choice::Start, Choice::Stop, Choice::Open, Choice::Quit];

/// The cat's head (assets/brand/menubar), at 1x and 2x: eyes closed when idle, open while
/// recording. Built into the executable so that it shows outside the bundle too.
const IDLE: [&[u8]; 2] = [
    include_bytes!("../../../assets/brand/menubar/MenubarIdleTemplate.png"),
    include_bytes!("../../../assets/brand/menubar/MenubarIdleTemplate@2x.png"),
];
const RECORDING: [&[u8]; 2] = [
    include_bytes!("../../../assets/brand/menubar/MenubarRecordingTemplate.png"),
    include_bytes!("../../../assets/brand/menubar/MenubarRecordingTemplate@2x.png"),
];
/// The menu bar icon's size, in points.
const ICON_SIZE: NSSize = NSSize { width: 18.0, height: 18.0 };

/// The target of the menu lines and of the duration timer.
struct Target {
    choose: Box<dyn Fn(Choice)>,
    /// The duration line and the time the recording started, while it is running.
    duration: RefCell<Option<(Retained<NSMenuItem>, Instant)>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class doesn't override dealloc.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GreffierMenubarTarget"]
    #[ivars = Target]
    struct MenubarTarget;

    impl MenubarTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, line: &NSMenuItem) {
            if let Some(&c) = CHOICES.get(line.tag() as usize) {
                (self.ivars().choose)(c);
            }
        }

        /// The duration moves on even when the app doesn't send it again (menu open, window closed).
        #[unsafe(method(heartbeat:))]
        fn heartbeat(&self, _timer: &NSTimer) {
            if let Some((line, start)) = &*self.ivars().duration.borrow() {
                line.setTitle(&NSString::from_str(&duration_text(start.elapsed().as_secs_f64())));
            }
        }
    }
);

/// Greffier's icon in the menu bar. It disappears when dropped.
pub struct MenubarIcon {
    mtm: MainThreadMarker,
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    target: Retained<MenubarTarget>,
    timer: Option<Retained<NSTimer>>,
    /// The shape of the menu shown (the state without the duration): it is rebuilt only when this changes.
    shape: Option<(Option<bool>, usize)>,
}

impl MenubarIcon {
    /// Puts up the icon. `choose` receives the menu choices, on the main thread. `None` off the
    /// main thread.
    pub fn new(choose: impl Fn(Choice) + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        item.setMenu(Some(&menu));
        let target = MenubarTarget::alloc(mtm).set_ivars(Target { choose: Box::new(choose), duration: RefCell::new(None) });
        // SAFETY: NSObject's `init`, on a freshly allocated instance.
        let target: Retained<MenubarTarget> = unsafe { msg_send![super(target), init] };
        Some(MenubarIcon { mtm, item, menu, target, timer: None, shape: None })
    }

    /// Shows the app's state: the icon's look, the menu lines, the duration.
    pub fn show(&mut self, state: State) {
        let shape = match state {
            State::Ready { possible, .. } => (Some(possible), state.waiting()),
            State::Recording { .. } => (None, state.waiting()),
        };
        let m = menu(state);
        if self.shape != Some(shape) {
            self.shape = Some(shape);
            self.draw_icon(m.icon);
            self.fill(&m.lines);
            self.schedule_timer(m.icon == Icon::Recording);
        }
        if let State::Recording { duration, .. } = state
            && let Some((line, start)) = &mut *self.target.ivars().duration.borrow_mut()
        {
            *start = Instant::now() - Duration::from_secs_f64(duration.max(0.0));
            line.setTitle(&NSString::from_str(&duration_text(duration)));
        }
    }

    fn draw_icon(&self, icon: Icon) {
        let Some(button) = self.item.button(self.mtm) else { return };
        let (pngs, description, tint) = match icon {
            Icon::Idle => (IDLE, "Greffier", None),
            Icon::Recording => (RECORDING, "Greffier : enregistrement en cours", Some(NSColor::systemRedColor())),
        };
        match template_image(&pngs, description) {
            Some(image) => {
                button.setImage(Some(&image));
                button.setTitle(&NSString::new());
            }
            None => {
                button.setImage(None);
                button.setTitle(&NSString::from_str(if icon == Icon::Idle { "Greffier" } else { "● Greffier" }));
            }
        }
        button.setContentTintColor(tint.as_deref());
    }

    fn fill(&self, lines: &[Line]) {
        self.menu.removeAllItems();
        let mut duration = None;
        for l in lines {
            let item = match l {
                Line::Separator => NSMenuItem::separatorItem(self.mtm),
                Line::Info(text) => {
                    let item = self.line(text, None);
                    item.setEnabled(false);
                    duration = Some(item.clone());
                    item
                }
                Line::Note(text) => {
                    let item = self.line(text, None);
                    item.setEnabled(false);
                    item
                }
                Line::Choice { text, choice, active } => {
                    let item = self.line(text, Some(*choice));
                    item.setEnabled(*active);
                    item
                }
            };
            self.menu.addItem(&item);
        }
        *self.target.ivars().duration.borrow_mut() = duration.map(|l| (l, Instant::now()));
    }

    fn line(&self, text: &str, choice: Option<Choice>) -> Retained<NSMenuItem> {
        let action = choice.map(|_| sel!(choose:));
        // SAFETY: `choose:` exists on the target and takes the NSMenuItem that sends it.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(self.mtm), &NSString::from_str(text), action, &NSString::new()) };
        if let Some(c) = choice {
            item.setTag(CHOICES.iter().position(|&x| x == c).unwrap_or(0) as isize);
            // SAFETY: the target lives as long as the icon, which holds the menu.
            unsafe { item.setTarget(Some(&self.target as &AnyObject)) };
        }
        item
    }

    /// A timer, in all run loop modes (also while the menu is open), for the length of the
    /// recording.
    fn schedule_timer(&mut self, recording: bool) {
        match (recording, &self.timer) {
            (true, None) => {
                // SAFETY: `heartbeat:` exists on the target and takes the timer; it runs on the
                // main thread's run loop, the target's.
                let t = unsafe { NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(0.5, &self.target, sel!(heartbeat:), None, true) };
                // SAFETY: added to the main run loop, from the main thread.
                unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes) };
                self.timer = Some(t);
            }
            (false, Some(t)) => {
                t.invalidate();
                self.timer = None;
            }
            _ => {}
        }
    }
}

/// A template image (black and alpha, tinted by macOS for the menu bar) made of one PNG per
/// resolution, all shown at [`ICON_SIZE`].
fn template_image(pngs: &[&[u8]], description: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::initWithSize(NSImage::alloc(), ICON_SIZE);
    for png in pngs {
        let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(png))?;
        rep.setSize(ICON_SIZE);
        image.addRepresentation(&rep);
    }
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(&NSString::from_str(description)));
    Some(image)
}

impl Drop for MenubarIcon {
    fn drop(&mut self) {
        if let Some(t) = self.timer.take() {
            t.invalidate();
        }
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

const APP_CHOICES: [AppChoice; 2] = [AppChoice::Settings, AppChoice::Quit];

/// The target of the application menu's own items.
struct AppTarget {
    choose: Box<dyn Fn(AppChoice)>,
    /// Whether each of [`APP_CHOICES`] can be picked now.
    active: Cell<[bool; 2]>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class doesn't override dealloc.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GreffierAppMenuTarget"]
    #[ivars = AppTarget]
    struct AppMenuTarget;

    impl AppMenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            if let Some(&c) = APP_CHOICES.get(item.tag() as usize) {
                (self.ivars().choose)(c);
            }
        }

        /// AppKit asks before showing the menu and before a key equivalent picks an item: a
        /// greyed out item doesn't run, from the menu or the keyboard.
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            self.ivars().active.get().get(item.tag() as usize).copied().unwrap_or(false)
        }
    }
);

/// The application menu (the menu bar's « Greffier » menu), Greffier's own.
///
/// It is not Rune's: Rune keeps the menu winit makes (About, Hide, Quit, in English, with the
/// executable's name) or, for an app that starts as an accessory, the empty one AppKit or Rune
/// made, and its public API can neither take items out of it nor title them. So its items are
/// replaced here, once the window's menus are in place; Rune's own menus (Édition, Fichier,
/// Fenêtre) are left alone.
pub struct AppMenu {
    target: Retained<AppMenuTarget>,
}

impl AppMenu {
    /// Puts Greffier's items in the application menu, for `state`. `choose` receives Greffier's
    /// choices, on the main thread. `None` off the main thread.
    pub fn install(state: State, choose: impl Fn(AppChoice) + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        let target = AppMenuTarget::alloc(mtm).set_ivars(AppTarget { choose: Box::new(choose), active: Cell::new([true; 2]) });
        // SAFETY: NSObject's `init`, on a freshly allocated instance.
        let target: Retained<AppMenuTarget> = unsafe { msg_send![super(target), init] };
        let root = app.mainMenu().unwrap_or_else(|| {
            let root = NSMenu::new(mtm);
            app.setMainMenu(Some(&root));
            root
        });
        let first = if root.numberOfItems() > 0 { root.itemAtIndex(0) } else { None };
        let top = match first {
            Some(top) => top,
            None => {
                let top = NSMenuItem::new(mtm);
                root.insertItem_atIndex(&top, 0);
                top
            }
        };
        // A new menu rather than the old one emptied: an app started as an accessory gets
        // Rune's app items in the old one when it shows its Dock icon (`set_dock_icon`).
        let menu = NSMenu::new(mtm);
        menu.setTitle(&NSString::from_str("Greffier"));
        let lines = app_menu(state);
        for l in &lines {
            let item = match l {
                AppLine::Separator => NSMenuItem::separatorItem(mtm),
                AppLine::Services(text) => {
                    let services = NSMenu::new(mtm);
                    services.setTitle(&NSString::from_str(text));
                    let item = app_menu_item(mtm, text, None, None);
                    item.setSubmenu(Some(&services));
                    app.setServicesMenu(Some(&services));
                    item
                }
                AppLine::Standard { text, action, key } => {
                    let selector = match action {
                        Standard::About => sel!(orderFrontStandardAboutPanel:),
                        Standard::Hide => sel!(hide:),
                        Standard::HideOthers => sel!(hideOtherApplications:),
                        Standard::ShowAll => sel!(unhideAllApplications:),
                    };
                    // No target: AppKit sends it to the application, which answers all four.
                    app_menu_item(mtm, text, Some(selector), *key)
                }
                AppLine::Choice { text, choice, key, .. } => {
                    let item = app_menu_item(mtm, text, Some(sel!(choose:)), *key);
                    item.setTag(APP_CHOICES.iter().position(|c| c == choice).unwrap_or(0) as isize);
                    // SAFETY: the target lives as long as the `AppMenu`, which the app keeps as
                    // long as it runs.
                    unsafe { item.setTarget(Some(&target as &AnyObject)) };
                    item
                }
            };
            menu.addItem(&item);
        }
        top.setSubmenu(Some(&menu));
        let app_menu = AppMenu { target };
        app_menu.show(state);
        Some(app_menu)
    }

    /// Follows the app's state ([`app_menu`]: which of Greffier's items are active).
    pub fn show(&self, state: State) {
        let mut active = [false; 2];
        for l in app_menu(state) {
            if let AppLine::Choice { choice, active: a, .. } = l
                && let Some(i) = APP_CHOICES.iter().position(|&c| c == choice)
            {
                active[i] = a;
            }
        }
        self.target.ivars().active.set(active);
    }
}

fn app_menu_item(mtm: MainThreadMarker, text: &str, action: Option<Sel>, key: Option<Key>) -> Retained<NSMenuItem> {
    let equivalent = key.map(|k| NSString::from_str(&k.key.to_string())).unwrap_or_default();
    // SAFETY: each action exists on its receiver (the application, or the target) and takes the
    // NSMenuItem that sends it.
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(text), action, &equivalent) };
    if key.is_some_and(|k| k.option) {
        item.setKeyEquivalentModifierMask(NSEventModifierFlags::Option | NSEventModifierFlags::Command);
    }
    item
}

/// Whether some of the app's window can be seen: shown, not minimized, not wholly covered by other
/// windows, its screen awake (AppKit's occlusion state). The window is the titled one; the menu
/// bar icon's window and Rune's panels are not titled or are panels. Off the main thread, where
/// AppKit cannot be asked, it is taken as seen.
pub fn window_seen() -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return true };
    NSApplication::sharedApplication(mtm).windows().iter().any(|w| {
        w.styleMask().contains(NSWindowStyleMask::Titled) && !w.isKindOfClass(NSPanel::class()) && w.occlusionState().contains(NSWindowOcclusionState::Visible)
    })
}
