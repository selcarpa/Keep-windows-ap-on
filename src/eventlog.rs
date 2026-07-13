use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::EventLog::{
    DeregisterEventSource, RegisterEventSourceW, ReportEventW, REPORT_EVENT_TYPE,
};

const SOURCE: &str = "AutoWiFi";
const EVENT_ID: u32 = 1000;

pub struct EventLog {
    handle: windows::Win32::Foundation::HANDLE,
}

unsafe impl Send for EventLog {}
unsafe impl Sync for EventLog {}

impl EventLog {
    pub unsafe fn open() -> Option<Self> {
        let src = HSTRING::from(SOURCE);
        let h = unsafe { RegisterEventSourceW(PCWSTR::null(), &src) }.ok()?;
        Some(Self { handle: h })
    }

    pub fn info(&self, msg: &str) {
        self.write(REPORT_EVENT_TYPE(0x0004), msg);
    }

    pub fn warn(&self, msg: &str) {
        self.write(REPORT_EVENT_TYPE(0x0002), msg);
    }

    pub fn error(&self, msg: &str) {
        self.write(REPORT_EVENT_TYPE(0x0001), msg);
    }

    fn write(&self, ty: REPORT_EVENT_TYPE, msg: &str) {
        unsafe {
            let wide: Vec<u16> = msg.encode_utf16().collect();
            let pcwstr = PCWSTR(wide.as_ptr());
            let strings: [PCWSTR; 1] = [pcwstr];
            let _ = ReportEventW(self.handle, ty, 0, EVENT_ID, None, 0, Some(&strings), None);
        }
    }
}

impl Drop for EventLog {
    fn drop(&mut self) {
        unsafe {
            let _ = DeregisterEventSource(self.handle);
        }
    }
}
