//! YouTube's own Skip button, pressed from the bar. Hull reads the page the way a screen reader does and presses that
//! button when YouTube shows it: nothing is blocked, changed or skipped before YouTube allows it. Only the tab in front of a
//! browser window can be read. Call from an MTA worker: it waits on the browser.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Accessibility::{IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId, UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_NamePropertyId};
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
use windows::core::BOOL;

use super::{media_go, tasks};
use crate::util;

const SKIP: [&str; 3] = ["ytp-skip-ad-button", "ytp-ad-skip-button-modern", "ytp-ad-skip-button"];

/// Whether a class attribute is that of YouTube's Skip button. By class, not by name: the name is in the user's language,
/// and "Skip navigation" is a button too.
pub fn is_skip_class(class: &str) -> bool {
    class.split_whitespace().any(|c| SKIP.contains(&c))
}

/// Whether a window is a browser that shows YouTube (its title is the tab in front).
pub fn shows_youtube(title: &str, class: &str) -> bool {
    (class == "Chrome_WidgetWin_1" || class == "MozillaWindowClass") && title.contains("YouTube")
}

fn browsers() -> Vec<HWND> {
    tasks::list().into_iter().filter(|t| shows_youtube(&t.title, &util::class_name(t.hwnd))).map(|t| t.hwnd).collect()
}

/// Where a window's web page is. Chrome and Edge have a window of its own for it (asking that one is also what has them
/// describe the page); Firefox has not.
fn pages(window: HWND) -> Vec<HWND> {
    unsafe extern "system" fn page(h: HWND, l: LPARAM) -> BOOL {
        if util::class_name(h) == "Chrome_RenderWidgetHostHWND" {
            let v = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
            v.push(h);
        }
        BOOL(1)
    }
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(window), Some(page), LPARAM(&mut found as *mut _ as isize));
    }
    if found.is_empty() {
        found.push(window);
    }
    found
}

fn buttons(ua: &IUIAutomation, window: HWND) -> Vec<IUIAutomationElement> {
    pages(window).into_iter().flat_map(|p| media_go::all_of(ua, p, UIA_ButtonControlTypeId, &[UIA_ClassNamePropertyId, UIA_IsEnabledPropertyId])).collect()
}

fn class_of(e: &IUIAutomationElement) -> String {
    unsafe { e.CachedClassName() }.map(|c| String::from_utf16_lossy(&c)).unwrap_or_default()
}

/// The Skip button of a window, when YouTube offers it.
fn skip_button(ua: &IUIAutomation, window: HWND) -> Option<IUIAutomationElement> {
    buttons(ua, window).into_iter().find(|b| is_skip_class(&class_of(b)) && unsafe { b.CachedIsEnabled() }.is_ok_and(|v| v.as_bool()))
}

/// Whether an ad can be skipped now. With no browser showing YouTube nothing is read.
pub fn offered() -> bool {
    let windows = browsers();
    !windows.is_empty() && media_go::automation().is_some_and(|ua| windows.into_iter().any(|w| skip_button(&ua, w).is_some()))
}

/// Presses YouTube's button, and says whether YouTube still offers it afterwards. Where it does not take the press, its
/// window comes up, to press it there.
pub fn press() -> bool {
    let Some(ua) = media_go::automation() else { return false };
    for w in browsers() {
        let Some(b) = skip_button(&ua, w) else { continue };
        let pressed = unsafe { b.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) }.is_ok();
        // YouTube takes a moment to take its button away.
        let gone = pressed && (0..8).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            skip_button(&ua, w).is_none()
        });
        if !gone {
            tasks::activate(w);
        }
        return !gone;
    }
    false
}

/// For `hull probe skipad`: what the browsers tell. No titles: the player's class names, and the words of short buttons that
/// say skip.
pub fn report() {
    let windows = browsers();
    println!("browser windows with YouTube in front: {}", windows.len());
    let Some(ua) = media_go::automation() else { return println!("Windows' automation is not available") };
    for (i, w) in windows.into_iter().enumerate() {
        let parts = pages(w);
        let page = if parts == [w] { "the window itself" } else { "the page's own window" };
        let all: Vec<IUIAutomationElement> = parts.iter().flat_map(|p| media_go::all_of(&ua, *p, UIA_ButtonControlTypeId, &[UIA_ClassNamePropertyId, UIA_IsEnabledPropertyId, UIA_NamePropertyId, UIA_AutomationIdPropertyId])).collect();
        let with_class = all.iter().filter(|b| !class_of(b).is_empty()).count();
        println!("window {i}: read from {page}: {} buttons, {with_class} with a class name, a skip button: {}", all.len(), skip_button(&ua, w).is_some());
        for b in &all {
            let (class, name) = (class_of(b), unsafe { b.CachedName() }.map(|n| String::from_utf16_lossy(&n)).unwrap_or_default());
            let players = class.contains("ytp-") && (class.contains("ad-") || class.contains("skip"));
            if players || may_print(&name) {
                let id = unsafe { b.CachedAutomationId() }.map(|n| String::from_utf16_lossy(&n)).unwrap_or_default();
                let enabled = unsafe { b.CachedIsEnabled() }.is_ok_and(|v| v.as_bool());
                let words = if may_print(&name) { name.as_str() } else { "" };
                println!("  class \"{class}\", id \"{id}\", words \"{words}\", enabled {enabled}");
            }
        }
    }
}

/// What the bar shows of the Skip button. The looks and the presses run on workers and answer late, so an answer has to
/// say which round it is of.
#[derive(Default)]
pub struct Watch {
    shown: bool,
    /// Goes up with each press: what was looked at before it is of no use after.
    round: u32,
    looking: bool,
    pressing: bool,
}

impl Watch {
    pub fn shown(&self) -> bool {
        self.shown
    }
    /// Takes a turn to look: its round, or None while a look or a press is under way (a slow browser is not asked again
    /// before it has answered).
    pub fn look(&mut self) -> Option<u32> {
        let free = !self.looking && !self.pressing;
        self.looking |= free;
        free.then_some(self.round)
    }
    /// What the look of a round found.
    pub fn saw(&mut self, round: u32, offered: bool) {
        self.looking = false;
        if round == self.round {
            self.shown = offered;
        }
    }
    /// The user presses the button.
    pub fn press(&mut self) {
        self.shown = false;
        self.pressing = true;
        self.round = self.round.wrapping_add(1);
    }
    /// The press is over; whether YouTube still offers the button.
    pub fn pressed(&mut self, still: bool) {
        self.pressing = false;
        self.shown = still;
    }
    /// Nothing plays any more.
    pub fn clear(&mut self) {
        self.shown = false;
    }
}

/// Whether the probe may print a button's words: only a few of them that say skip, never what could be a video's title.
fn may_print(name: &str) -> bool {
    name.chars().count() <= 24 && name.to_lowercase().contains("skip")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_s_skip_button_is_taken() {
        assert!(is_skip_class("ytp-skip-ad-button"));
        assert!(is_skip_class("ytp-ad-skip-button-modern ytp-button"));
        assert!(is_skip_class("ytp-ad-skip-button ytp-button"));
        assert!(!is_skip_class("ytp-ad-skip-button-container"));
        assert!(!is_skip_class("ytp-skip-intro-button"));
        assert!(!is_skip_class("skip-navigation"));
        assert!(!is_skip_class(""));
    }

    #[test]
    fn a_look_from_before_the_press_does_not_bring_the_button_back() {
        let mut w = Watch::default();
        let first = w.look().unwrap();
        w.saw(first, true);
        assert!(w.shown());
        // A look is on its way when the user presses.
        let late = w.look().unwrap();
        w.press();
        assert!(!w.shown());
        w.saw(late, true);
        assert!(!w.shown(), "it saw the page as it was before the press");
        assert_eq!(w.look(), None, "nothing is asked while the press is under way");
        w.pressed(false);
        assert!(!w.shown());
        // The next ad is offered as the first was.
        let next = w.look().unwrap();
        w.saw(next, true);
        assert!(w.shown());
    }

    #[test]
    fn a_press_youtube_does_not_take_brings_the_button_back() {
        let mut w = Watch::default();
        w.press();
        w.pressed(true);
        assert!(w.shown());
    }

    #[test]
    fn one_look_at_a_time() {
        let mut w = Watch::default();
        let r = w.look().unwrap();
        assert_eq!(w.look(), None);
        w.saw(r, false);
        assert!(w.look().is_some());
    }

    #[test]
    fn the_probe_prints_no_titles() {
        assert!(may_print("Skip"));
        assert!(may_print("Skip Ads"));
        assert!(!may_print("Evening song"));
        assert!(!may_print("How to skip a stone across a very wide river"));
    }

    #[test]
    fn only_browsers_that_show_youtube_are_read() {
        assert!(shows_youtube("Evening song - YouTube - Google Chrome", "Chrome_WidgetWin_1"));
        assert!(shows_youtube("Evening song - YouTube Music — Mozilla Firefox", "MozillaWindowClass"));
        assert!(!shows_youtube("YouTube notes.txt - Notepad", "Notepad"));
        assert!(!shows_youtube("Inbox - Google Chrome", "Chrome_WidgetWin_1"));
    }
}
