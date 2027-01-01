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

/// Presses YouTube's button. Where YouTube does not take the press, its window comes up, to press it there.
pub fn press() {
    let Some(ua) = media_go::automation() else { return };
    for w in browsers() {
        let Some(b) = skip_button(&ua, w) else { continue };
        let pressed = unsafe { b.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) }.is_ok();
        std::thread::sleep(std::time::Duration::from_millis(800));
        if !pressed || skip_button(&ua, w).is_some() {
            tasks::activate(w);
        }
        return;
    }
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
