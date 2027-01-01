//! A small video that stays on top: Firefox and the browsers built on it (Zen) have their own picture-in-picture, which
//! Hull starts for the tab that plays. Call from an MTA worker: it waits on the browser.
//!
//! Zen's own button in the address bar is pressed, as a screen reader would, with the browser left where it is. Where that
//! does nothing, the browser is brought up for its shortcut (Ctrl+Shift+]), which only the window with the keyboard takes.
//! Either one a second time closes the video again.

use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_OEM_6, VK_SHIFT, VkKeyScanW};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, BSTR, w};

use super::{media_go, tasks};
use crate::util;

/// The address bar's button, as Firefox names it.
const BUTTON: &str = "picture-in-picture-button";

/// The windows of Firefox and what is built on it.
fn browsers() -> impl Iterator<Item = HWND> {
    let next = |after: Option<HWND>| unsafe { FindWindowExW(None, after, w!("MozillaWindowClass"), None) }.ok();
    std::iter::successors(next(None), move |h| next(Some(*h))).filter(|h| unsafe { IsWindowVisible(*h).as_bool() })
}

/// Whether one can be started for what this app plays.
pub fn can(source: &str) -> bool {
    browsers().any(|h| media_go::is_source(tasks::app_id(h).as_deref(), tasks::program_of(h).map(|p| p.1).as_deref(), source))
}

/// The windows on the screen of the program that owns `hwnd`: the small video is one of them.
fn windows_of(hwnd: HWND) -> Vec<isize> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let (pid, found) = unsafe { &mut *(lparam.0 as *mut (u32, Vec<isize>)) };
        let mut of = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut of));
            if of == *pid && IsWindowVisible(hwnd).as_bool() {
                found.push(hwnd.0 as isize);
            }
        }
        true.into()
    }
    let mut seen = (0u32, Vec::new());
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut seen.0));
        let _ = EnumWindows(Some(cb), LPARAM(&mut seen as *mut _ as isize));
    }
    seen.1.sort_unstable();
    seen.1
}

/// Waits a moment for a small video to come, or to go.
fn changed(hwnd: HWND, had: &[isize]) -> bool {
    // A browser that is out of sight can be slow, and a second try would close what the first one opened.
    (0..25).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        windows_of(hwnd) != had
    })
}

fn button(ua: &IUIAutomation, hwnd: HWND) -> Option<IUIAutomationElement> {
    unsafe {
        let of_id = ua.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(BUTTON))).ok()?;
        ua.ElementFromHandle(hwnd).ok()?.FindFirst(TreeScope_Descendants, &of_id).ok()
    }
}

fn press_button(hwnd: HWND) -> bool {
    media_go::automation().and_then(|ua| button(&ua, hwnd)).is_some_and(|b| unsafe {
        b.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok()
    })
}

/// Types Ctrl+Shift+] into whatever has the keyboard.
fn shortcut() {
    let bracket = VIRTUAL_KEY(bracket_key(unsafe { VkKeyScanW(']' as u16) }));
    let key = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    let down = [VK_CONTROL, VK_SHIFT, bracket].map(|k| key(k, KEYBD_EVENT_FLAGS(0)));
    let up = [bracket, VK_SHIFT, VK_CONTROL].map(|k| key(k, KEYEVENTF_KEYUP));
    unsafe {
        SendInput(&[down, up].concat(), std::mem::size_of::<INPUT>() as i32);
    }
}

/// Starts the small video of the tab that plays, out of sight where it can.
pub fn start() {
    let Some((source, title)) = super::media::source() else { return };
    if !can(&source) {
        return;
    }
    let before = unsafe { GetForegroundWindow() };
    let Some(hwnd) = media_go::window(&source, &title) else { return };
    // The tab that was chosen shows its button a moment later.
    std::thread::sleep(Duration::from_millis(300));
    let had = windows_of(hwnd);
    let mut done = press_button(hwnd) && changed(hwnd, &had);
    if !done {
        tasks::activate(hwnd);
        std::thread::sleep(Duration::from_millis(300));
        // Keys go nowhere but to the browser.
        if unsafe { GetForegroundWindow() } == hwnd {
            shortcut();
            done = changed(hwnd, &had);
        }
    }
    // Where the browser or its video took the front, the window that had it gets it back. Where nothing came of it, the
    // browser stays up: it is where to try by hand.
    let front = unsafe { GetForegroundWindow() };
    if done && front != before && util::window_pid(front) == util::window_pid(hwnd) && tasks::list().iter().any(|t| t.hwnd == before) {
        std::thread::sleep(Duration::from_millis(200));
        tasks::activate(before);
    }
}

/// For `hull probe media`: what was found, without a title.
pub fn report() {
    let Some((source, _)) = super::media::source() else { return };
    println!("a small video can be started: {}", can(&source));
    let Some(ua) = media_go::automation() else { return };
    for (i, h) in browsers().enumerate() {
        let found = button(&ua, h);
        let pressable = found.as_ref().is_some_and(|b| unsafe { b.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }.is_ok());
        println!("  browser window {i}: picture-in-picture button in the address bar: {}, can be pressed: {pressable}", found.is_some());
    }
}

/// For `hull probe mini`: each step of starting the small video from behind, and whether the browser came to the front at
/// it. Hull raises no window and types nothing here. No titles are printed, only what Zen calls its own buttons.
pub fn trace() {
    let Some((source, title)) = super::media::source() else { return println!("nothing plays") };
    println!("played by: {source}; a browser window of it is known: {}", can(&source));
    println!("a browser window shows the title already: {}", tasks::list().iter().any(|t| browsers().any(|h| h == t.hwnd) && media_go::names_it(&t.title, &title)));
    let Some(ua) = media_go::automation() else { return println!("UI Automation does not answer") };
    let in_front = |h: HWND| util::window_pid(unsafe { GetForegroundWindow() }) == util::window_pid(h);
    let before = browsers().any(|h| in_front(h));
    let Some(hwnd) = media_go::window(&source, &title) else { return println!("no window was found") };
    std::thread::sleep(Duration::from_millis(500));
    println!("browser in front: {before} at the start, {} once the tab was chosen", in_front(hwnd));
    let Some(found) = button(&ua, hwnd) else {
        println!("no picture-in-picture button was found; the buttons of the address bar that Hull can see:");
        for b in media_go::all_of(&ua, hwnd, UIA_ButtonControlTypeId, &[UIA_AutomationIdPropertyId]) {
            let id = unsafe { b.CachedAutomationId() }.map(|i| String::from_utf16_lossy(&i)).unwrap_or_default();
            if id.contains("urlbar") || id.contains("picture") || id.contains("page-action") {
                println!("  {id}");
            }
        }
        return;
    };
    // The two ways a screen reader has of pressing a button, one after the other until a window comes or goes.
    let had = windows_of(hwnd);
    let invoke = || unsafe { found.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()) };
    let default = || unsafe { found.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId).and_then(|p| p.DoDefaultAction()) };
    let ways: [(&str, &dyn Fn() -> windows::core::Result<()>); 2] = [("Invoke", &invoke), ("the default action", &default)];
    for (name, press) in ways {
        let said = press();
        let came = changed(hwnd, &had);
        println!("pressed by {name}: {}; a window came or went: {came}; browser in front: {}", said.map_or_else(|e| e.code().to_string(), |()| "accepted".into()), in_front(hwnd));
        if came {
            return;
        }
    }
}

/// The virtual key of `]` for Ctrl+Shift+], from what `VkKeyScanW` answers for the keyboard's layout.
fn bracket_key(scan: i16) -> u16 {
    // The high byte says what is held to type it: with anything held, the key is the one US keyboards have it on.
    if scan >> 8 == 0 { scan as u16 } else { VK_OEM_6.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_s_key_follows_the_keyboard() {
        // US: a key of its own.
        assert_eq!(bracket_key(0x00DD), 0xDD);
        // Another layout has it on another key, typed without Shift or AltGr.
        assert_eq!(bracket_key(0x00BA), 0xBA);
        // Typed with AltGr, or not on the keyboard at all: Firefox takes the US key there.
        assert_eq!(bracket_key(0x0639), 0xDD);
        assert_eq!(bracket_key(-1), 0xDD);
    }
}
