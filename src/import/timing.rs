use humantime::format_duration;
use std::time::Duration;

pub fn human_duration(duration: Duration) -> String {
    let millis = duration.as_millis() as u64;
    if millis == 0 {
        return "<1ms".into();
    }
    format_duration(Duration::from_millis(millis)).to_string()
}
