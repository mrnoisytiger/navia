//! older settings files, brought up to this version one step at a time. settings added since are just absent, and stay
//! as they are here.

use serde_json::{Map, Value};

/// turns a file of version `n` into `n + 1`.
pub type Step = fn(&mut Map<String, Value>);

/// the step at `n - 1` takes version `n` up. never edit one once released. every released version keeps a sample file
/// in `tests/fixtures/settings`, read by a test.
pub const STEPS: &[Step] = &[scrobble_choice];

fn scrobble_choice(file: &mut Map<String, Value>) {
    let Some(value) = file.get_mut("account").and_then(|a| a.get_mut("settings")).and_then(|s| s.get_mut("reporting.scrobble")) else { return };
    if let Some(enabled) = value.as_bool() {
        *value = Value::from(if enabled { "server" } else { "off" });
    }
}

/// a file from a newer version is left as it is: what this one knows of it still applies.
pub fn upgrade(file: &mut Map<String, Value>, version: u64, steps: &[Step]) {
    for step in steps.iter().skip(usize::try_from(version.saturating_sub(1)).unwrap_or(usize::MAX)) {
        step(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn renamed(file: &mut Map<String, Value>) {
        let settings = file.get_mut("settings").and_then(Value::as_object_mut).unwrap();
        if let Some(v) = settings.remove("player.old_name") {
            settings.insert("player.position".into(), v);
        }
    }

    fn doubled(file: &mut Map<String, Value>) {
        let settings = file.get_mut("settings").and_then(Value::as_object_mut).unwrap();
        if let Some(n) = settings.get("playback.crossfade_seconds").and_then(Value::as_i64) {
            settings.insert("playback.crossfade_seconds".into(), json!(n * 2));
        }
    }

    #[test]
    fn a_file_goes_through_the_steps_after_its_version_only() {
        let file = || json!({"settings": {"player.old_name": "bar", "playback.crossfade_seconds": 3}}).as_object().unwrap().clone();
        let mut first = file();
        upgrade(&mut first, 1, &[renamed, doubled]);
        assert_eq!(Value::Object(first), json!({"settings": {"player.position": "bar", "playback.crossfade_seconds": 6}}));
        let mut second = file();
        upgrade(&mut second, 2, &[renamed, doubled]);
        assert_eq!(second["settings"]["player.old_name"], "bar");
        assert_eq!(second["settings"]["playback.crossfade_seconds"], 6);
        for current in [3, 99] {
            let mut newer = file();
            upgrade(&mut newer, current, &[renamed, doubled]);
            assert_eq!(newer, file());
        }
    }

    #[test]
    fn old_scrobbling_flags_become_off_or_server() {
        for (enabled, choice) in [(false, "off"), (true, "server")] {
            let mut file = json!({"account": {"settings": {"reporting.scrobble": enabled, "playback.autoplay": true}}}).as_object().unwrap().clone();
            upgrade(&mut file, 1, STEPS);
            assert_eq!(Value::Object(file), json!({"account": {"settings": {"reporting.scrobble": choice, "playback.autoplay": true}}}));
        }
    }

    #[test]
    fn scrobbling_migration_leaves_absent_or_other_values_alone() {
        let files = [
            json!({}),
            json!({"account": null}),
            json!({"account": []}),
            json!({"account": {"settings": null}}),
            json!({"account": {"settings": []}}),
            json!({"account": {"settings": {}}}),
            json!({"account": {"settings": {"reporting.scrobble": null}}}),
            json!({"account": {"settings": {"reporting.scrobble": 1}}}),
            json!({"account": {"settings": {"reporting.scrobble": "off"}}}),
            json!({"account": {"settings": {"reporting.scrobble": "server"}}}),
            json!({"account": {"settings": {"reporting.scrobble": "listenbrainz"}}}),
        ];
        for file in files {
            let mut upgraded = file.as_object().unwrap().clone();
            upgrade(&mut upgraded, 1, STEPS);
            assert_eq!(Value::Object(upgraded), file);
        }
        for version in [2, 99] {
            let mut file = json!({"account": {"settings": {"reporting.scrobble": true}}}).as_object().unwrap().clone();
            let unchanged = file.clone();
            upgrade(&mut file, version, STEPS);
            assert_eq!(file, unchanged);
        }
    }
}
