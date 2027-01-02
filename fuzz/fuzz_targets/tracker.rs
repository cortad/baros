#![no_main]

use baros::object::{Link, check_tracker_name, check_url};
use baros::tracker::{Project, Reply, web_base};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(Reply::Started { run, experiment, .. }) = Reply::parse(bytes) {
        assert!(check_tracker_name(&run).is_ok() && check_tracker_name(&experiment).is_ok());
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    if let Some(base) = web_base(text) {
        assert!(check_url(&base).is_ok() && !base.contains('@'), "{base}");
    }
    if let Ok(link) = Link::decode(text) {
        assert_eq!(link.encode(), text, "one link decodes from two lines");
    }
    if let Ok(Project { entity, project }) = Project::parse(text) {
        assert_eq!(format!("{entity}/{project}"), text);
    }
});
