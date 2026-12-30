//! Which tab a window of Terminal's shows. Terminal tells of its tabs, and shows another one, only
//! through what Windows has for screen readers.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationSelectionItemPattern, TreeScope_Descendants, UIA_ControlTypePropertyId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::core::{Interface, Result};

/// Terminal answers in some milliseconds. The guard has other windows to look after should it hang.
const ANSWERS_WITHIN_MS: u32 = 300;

/// For the thread that made it.
pub(super) struct Tabs {
    windows: IUIAutomation2,
    shown: IUIAutomationCondition,
    // Last, as the others have to be gone when it ends.
    _com: Com,
}

pub(super) struct Tab(IUIAutomationElement);

struct Com;

impl Com {
    fn start() -> Result<Com> {
        // SAFETY: takes no pointers; `drop` ends it on the same thread, as a `Com` stays on it.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: only made after a start that worked.
        unsafe { CoUninitialize() };
    }
}

impl Tabs {
    pub fn new() -> Result<Tabs> {
        let com = Com::start()?;
        // SAFETY: COM runs on this thread for as long as what is made here is there.
        unsafe {
            let windows: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            windows.SetConnectionTimeout(ANSWERS_WITHIN_MS)?;
            windows.SetTransactionTimeout(ANSWERS_WITHIN_MS)?;
            let is_tab = windows.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TabItemControlTypeId.0),
            )?;
            let is_shown = windows.CreatePropertyCondition(
                UIA_SelectionItemIsSelectedPropertyId,
                &VARIANT::from(true),
            )?;
            let shown = windows.CreateAndCondition(&is_tab, &is_shown)?;
            Ok(Tabs {
                windows,
                shown,
                _com: com,
            })
        }
    }

    /// An error too when the window has no tabs.
    pub fn shown_in(&self, window: windows_sys::Win32::Foundation::HWND) -> Result<Tab> {
        // SAFETY: COM runs, and any number may be asked about.
        unsafe {
            let window = self.windows.ElementFromHandle(HWND(window))?;
            let tab = window.FindFirst(TreeScope_Descendants, &self.shown)?;
            Ok(Tab(tab))
        }
    }
}

impl Tab {
    fn choice(&self) -> Result<IUIAutomationSelectionItemPattern> {
        // SAFETY: COM runs for as long as the tab is there.
        unsafe { self.0.GetCurrentPattern(UIA_SelectionItemPatternId) }?.cast()
    }

    pub fn is_shown(&self) -> Result<bool> {
        // SAFETY: as above.
        Ok(unsafe { self.choice()?.CurrentIsSelected() }?.as_bool())
    }

    /// Has Terminal show it, which gives it the keys too.
    pub fn show(&self) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.choice()?.Select() }
    }
}
