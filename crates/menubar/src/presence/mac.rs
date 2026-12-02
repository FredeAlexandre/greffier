//! What AppKit tells and does for Greffier's presence: how macOS launched the app or asks it to
//! quit (the Apple event it is handling), the activation policy and activation that follow the
//! window, and the answer to `applicationShouldTerminate:`.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSTimer};

use super::{AppleEvent, Launch, QuitAsked};

/// `keyAEPropData`.
const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
/// `keyAEQuitReason`.
const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");

/// How the app was launched. Only true while AppKit handles the launch's Apple event: call it
/// from `applicationDidFinishLaunching` (Rune's first update, which runs from there, before the
/// first window). Later, or off the main thread, it says [`Launch::ByHand`].
pub fn launch() -> Launch {
    Launch::from_apple_event(current_apple_event())
}

fn current_apple_event() -> Option<AppleEvent> {
    MainThreadMarker::new()?;
    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
    let param = |keyword: u32| -> Option<u32> {
        // SAFETY: `paramDescriptorForKeyword:` takes an `AEKeyword` (u32) and returns a
        // descriptor or nil; `enumCodeValue` returns an `OSType` (u32).
        unsafe {
            let p: Option<Retained<NSAppleEventDescriptor>> = msg_send![&event, paramDescriptorForKeyword: keyword];
            p.map(|p| -> u32 { msg_send![&p, enumCodeValue] })
        }
    };
    // SAFETY: `eventID` returns an `AEEventID` (a `FourCharCode`, u32) and takes nothing.
    let id: u32 = unsafe { msg_send![&event, eventID] };
    Some(AppleEvent { id, launched_as: param(PROP_DATA), quit_reason: param(QUIT_REASON) })
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class doesn't override dealloc.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GreffierPresence"]
    struct Later;

    impl Later {
        #[unsafe(method(settle:))]
        fn settle(&self, _timer: &NSTimer) {
            settle(self.mtm());
        }

        #[unsafe(method(activate:))]
        fn activate(&self, _timer: &NSTimer) {
            activate(self.mtm());
        }

        #[unsafe(method(deactivate:))]
        fn deactivate(&self, _timer: &NSTimer) {
            deactivate(self.mtm());
        }

        #[unsafe(method(guardQuit:))]
        fn guard_quit(&self, _timer: &NSTimer) {
            install_quit_guard(self.mtm());
        }
    }
);

thread_local! {
    /// Whether the app wants its window open, and since when (`None`: since launch, the window
    /// never asked for).
    static WANTED: Cell<(bool, Option<Instant>)> = const { Cell::new((false, None)) };
    /// When the activation policy last changed.
    static FLIPPED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// How many more times a policy change AppKit refused is tried again.
    static TRIES: Cell<u32> = const { Cell::new(0) };
}

/// How many times a policy change AppKit refused (`setActivationPolicy:` returned NO, for
/// instance while a menu was tracking) is tried again, 0.1 s apart.
const RETRIES: u32 = 5;

/// Whether one of the app's windows is open: on screen or in the Dock (the menu bar icon's
/// window can't become main).
fn window_open(mtm: MainThreadMarker) -> bool {
    NSApplication::sharedApplication(mtm).windows().iter().any(|w| w.canBecomeMainWindow() && (w.isVisible() || w.isMiniaturized()))
}

fn seconds_since(t: Option<Instant>) -> f64 {
    t.map_or(f64::INFINITY, |t| t.elapsed().as_secs_f64())
}

/// The window opens (`true`) or closes: the Dock icon follows ([`super::dock`]), and the app is
/// activated with the window in front, or gives the activation back once it has no window
/// (winit activates the app at launch: launched at login, it would hold the keyboard with
/// nothing on screen). Call it before asking Rune to show the window, so that the Dock icon is
/// back first. Main thread only.
pub fn window_wanted(open: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    if WANTED.with(|w| w.get().0) != open {
        WANTED.with(|w| w.set((open, Some(Instant::now()))));
    }
    TRIES.with(|t| t.set(RETRIES));
    settle(mtm);
    // AppKit ignores an activation in the same turn as the switch to the regular policy (the
    // window would show behind the active app's), and the window shows later in this turn:
    // activate on the next one, after a status menu that was tracking has closed (a timer).
    if open {
        later(0.0, sel!(activate:));
    }
}

/// Brings the activation policy to what [`super::dock`] says for the window now, or asks again
/// when it says to wait.
fn settle(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let (wanted, since) = WANTED.with(Cell::get);
    let d = super::Dock {
        // Shown some other way (a policy AppKit missed): the window is open all the same.
        window_open: wanted || window_open(mtm),
        window_for: seconds_since(since),
        icon: app.activationPolicy() == NSApplicationActivationPolicy::Regular,
        since_flip: seconds_since(FLIPPED.with(Cell::get)),
    };
    let (policy, then) = match super::dock(d) {
        super::DockStep::Keep => return,
        super::DockStep::WaitFor(seconds) => return later(seconds, sel!(settle:)),
        super::DockStep::ShowIcon => (NSApplicationActivationPolicy::Regular, sel!(activate:)),
        super::DockStep::HideIcon => (NSApplicationActivationPolicy::Accessory, sel!(deactivate:)),
    };
    if app.setActivationPolicy(policy) {
        FLIPPED.with(|f| f.set(Some(Instant::now())));
        later(0.0, then);
    } else if TRIES.with(|t| t.replace(t.get().saturating_sub(1))) > 0 {
        later(0.1, sel!(settle:));
    } else {
        let icon = if policy == NSApplicationActivationPolicy::Regular { "show" } else { "hide" };
        eprintln!("greffier: macOS refused the activation policy {} times: the Dock icon may not {icon} until the window opens or closes again", RETRIES + 1);
    }
}

/// The app active, its window in front, if the window is still wanted and the Dock icon back.
fn activate(mtm: MainThreadMarker) {
    settle(mtm);
    let app = NSApplication::sharedApplication(mtm);
    if WANTED.with(|w| w.get().0) && app.activationPolicy() == NSApplicationActivationPolicy::Regular {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

/// The activation given back, if the app still has no window.
fn deactivate(mtm: MainThreadMarker) {
    if !WANTED.with(|w| w.get().0) && !window_open(mtm) {
        NSApplication::sharedApplication(mtm).deactivate();
    }
}

/// Sends `selector` to a fresh [`Later`] after `delay` seconds, on the main run loop.
fn later(delay: f64, selector: Sel) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let target = Later::alloc(mtm).set_ivars(());
    // SAFETY: NSObject's `init`, on a freshly allocated instance.
    let target: Retained<Later> = unsafe { msg_send![super(target), init] };
    // SAFETY: `selector` is one of the target's methods, which take the timer; the timer retains
    // the target until it fires once, on the main run loop (this thread's).
    unsafe { NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(delay, &target, selector, None, false) };
}

// --- Quitting ----------------------------------------------------------------------------------

/// `NSTerminateCancel`, `NSTerminateNow`.
const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;

type ShouldTerminate = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;
/// Answers whether to refuse a quit ([`guard_quit`]).
type Refuse = Box<dyn Fn(QuitAsked) -> bool>;

thread_local! {
    static REFUSE: RefCell<Option<Refuse>> = const { RefCell::new(None) };
}

/// The delegate's own `applicationShouldTerminate:` (Rune's), which a quit not refused goes on to.
static ORIGINAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());


extern "C" fn should_terminate(this: *mut AnyObject, selector: Sel, sender: *mut AnyObject) -> usize {
    let asked = QuitAsked::from_apple_event(current_apple_event());
    let refuse = std::panic::catch_unwind(|| REFUSE.with(|r| r.try_borrow().ok().and_then(|f| f.as_ref().map(|f| f(asked))).unwrap_or(false))).unwrap_or(false);
    if refuse {
        return TERMINATE_CANCEL;
    }
    let original = ORIGINAL.load(Ordering::Acquire);
    if original.is_null() {
        return TERMINATE_NOW;
    }
    // SAFETY: `original` is the implementation `applicationShouldTerminate:` had, with this ABI.
    let original: ShouldTerminate = unsafe { std::mem::transmute::<*mut c_void, ShouldTerminate>(original) };
    original(this, selector, sender)
}

/// Asks `refuse` before every quit macOS asks the app about (`applicationShouldTerminate:`: ⌘Q,
/// the Dock's Quit, a quit Apple event, a logout, restart or shutdown); `true` cancels it. A quit
/// not refused goes on as before (Rune's own answer). `refuse` runs on the main thread, inside
/// AppKit's call: it must answer at once. Installed on the next turn of the main run loop, once
/// Rune has added its answer to the app delegate. Main thread only; a later call replaces `refuse`.
pub fn guard_quit(refuse: impl Fn(QuitAsked) -> bool + 'static) {
    REFUSE.with(|r| *r.borrow_mut() = Some(Box::new(refuse)));
    later(0.0, sel!(guardQuit:));
}

thread_local! {
    /// How many more times the guard looks for Rune's answer on the app delegate.
    static GUARD_TRIES: Cell<u32> = const { Cell::new(10) };
}

/// Wraps the app delegate's own `applicationShouldTerminate:` (Rune's) with [`should_terminate`].
/// Only a method the delegate's class implements itself is replaced: an inherited one belongs
/// to a superclass, and adding one would skip Rune's answer. Without it (Rune's added later, or
/// never), it looks again a few times, then says quitting is not guarded.
fn install_quit_guard(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let selector = sel!(applicationShouldTerminate:);
    let retry = |why: &str| {
        if GUARD_TRIES.with(|t| t.replace(t.get().saturating_sub(1))) > 0 {
            later(0.2, sel!(guardQuit:));
        } else {
            eprintln!("greffier: {why}: quitting is not refused during a recording");
        }
    };
    // SAFETY: reading the delegate on the main thread.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&app, delegate] };
    let Some(delegate) = delegate else { return retry("the app has no delegate") };
    let Some(method) = delegate.class().instance_methods().iter().copied().find(|m| m.name() == selector) else {
        return retry("the app delegate does not answer applicationShouldTerminate: itself");
    };
    let ours = should_terminate as ShouldTerminate;
    // SAFETY: on the main thread. `ours` has the selector's ABI (`NSApplicationTerminateReply` is
    // an `NSUInteger`), as the implementation it replaces, which it calls.
    let old = unsafe { method.set_implementation(std::mem::transmute::<ShouldTerminate, Imp>(ours)) };
    if old as usize != ours as usize {
        ORIGINAL.store(old as *mut c_void, Ordering::Release);
    }
    // SAFETY: AppKit caches which optional methods its delegate answers when it is set.
    unsafe {
        let _: () = msg_send![&app, setDelegate: &*delegate];
    }
}
