use crate::js::Value;

pub(super) const MEDIA_CTOR: u64 = 61;
pub(super) const VIDEO_CTOR: u64 = 62;
pub(super) const AUDIO_CTOR: u64 = 63;
pub(super) const CAN_PLAY_TYPE: u64 = 64;

#[derive(Clone, Copy, Debug)]
pub struct VideoPlaybackState {
    pub current_time: f64,
    pub duration: f64,
    pub paused: bool,
    pub ended: bool,
    pub ready_state: u8,
    pub network_state: u8,
}

impl Default for VideoPlaybackState {
    fn default() -> Self {
        Self {
            current_time: 0.0,
            duration: f64::NAN,
            paused: true,
            ended: false,
            ready_state: 0,
            network_state: 0,
        }
    }
}

impl VideoPlaybackState {
    pub(super) fn normalized(self) -> Self {
        Self {
            current_time: if self.current_time.is_finite() {
                self.current_time.max(0.0)
            } else {
                0.0
            },
            duration: if self.duration >= 0.0 {
                self.duration
            } else {
                f64::NAN
            },
            ready_state: self.ready_state.min(4),
            network_state: self.network_state.min(3),
            ..self
        }
    }

    pub(super) fn property(self, name: &str) -> Value {
        match name {
            "currentTime" => Value::Number(self.current_time),
            "duration" => Value::Number(self.duration),
            "paused" => Value::Bool(self.paused),
            "ended" => Value::Bool(self.ended),
            "readyState" => Value::Number(f64::from(self.ready_state)),
            "networkState" => Value::Number(f64::from(self.network_state)),
            _ => constant(name),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum VideoPlaybackEvent {
    Play,
    Playing,
    Pause,
    LoadedMetadata,
    TimeUpdate,
    Ended,
    Error,
}

impl VideoPlaybackEvent {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Playing => "playing",
            Self::Pause => "pause",
            Self::LoadedMetadata => "loadedmetadata",
            Self::TimeUpdate => "timeupdate",
            Self::Ended => "ended",
            Self::Error => "error",
        }
    }
}

pub(super) fn is_media_element(tag: &str) -> bool {
    matches!(tag, "video" | "audio")
}

pub(super) fn constant(name: &str) -> Value {
    Value::Number(match name {
        "NETWORK_EMPTY" | "HAVE_NOTHING" => 0.0,
        "NETWORK_IDLE" | "HAVE_METADATA" => 1.0,
        "NETWORK_LOADING" | "HAVE_CURRENT_DATA" => 2.0,
        "NETWORK_NO_SOURCE" | "HAVE_FUTURE_DATA" => 3.0,
        "HAVE_ENOUGH_DATA" => 4.0,
        _ => return Value::Undefined,
    })
}

pub(super) fn can_play_type(value: &str) -> &'static str {
    let mut parts = value.split(';');
    let mime = parts.next().unwrap_or_default().trim();
    if !["video/mp4", "video/quicktime", "video/x-m4v"]
        .iter()
        .any(|supported| mime.eq_ignore_ascii_case(supported))
    {
        return "";
    }

    if let Some(parameter) = parts.next() {
        let Some((name, codecs)) = parameter.trim().split_once('=') else {
            return "";
        };
        if parts.next().is_some() || !name.trim().eq_ignore_ascii_case("codecs") {
            return "";
        }
        let codecs = codecs.trim();
        let codecs = codecs
            .strip_prefix('"')
            .and_then(|codecs| codecs.strip_suffix('"'))
            .unwrap_or(codecs);
        if !codecs.split(',').all(|codec| supports_codec(codec.trim())) {
            return "";
        }
    }

    // The native player decides whether the actual asset is decodable.
    "maybe"
}

fn supports_codec(codec: &str) -> bool {
    if codec == "mp4a.40.2" {
        return true;
    }
    codec.strip_prefix("avc1.").is_some_and(|profile_level| {
        profile_level.len() == 6
            && profile_level.bytes().all(|byte| byte.is_ascii_hexdigit())
            && matches!(&profile_level[..2], "42" | "4d" | "4D" | "64")
    })
}

#[cfg(test)]
mod tests {
    use super::super::{run, Document, MAX_MEDIA_TIME_UPDATES};
    use super::{VideoPlaybackEvent, VideoPlaybackState};

    #[test]
    fn native_updates_publish_media_state_and_trusted_events() {
        let mut document = Document::parse(
            br#"<video id="video"></video><p id="result"></p><script>
            let video = document.getElementById('video');
            let result = document.getElementById('result');
            video.duration = 7;
            video.paused = false;
            result.textContent = video.currentTime + ':' + video.duration + ':' +
                video.paused + ':' + video.ended + ':' + video.readyState + ':' + video.networkState;
            document.addEventListener('loadedmetadata', e => { result.textContent += ':capture'; }, true);
            document.addEventListener('loadedmetadata', e => { result.textContent += ':bubble'; });
            video.onloadedmetadata = function(e) {
                e.preventDefault();
                result.textContent += ':' + e.type + ':' + e.isTrusted + ':' + e.bubbles + ':' +
                    e.cancelable + ':' + e.defaultPrevented + ':' + (e.target === video) + ':' +
                    (e.currentTarget === this) + ':' + this.duration + ':' + this.readyState +
                    ':' + this.networkState;
                queueMicrotask(() => { result.textContent += ':microtask:' + e.eventPhase; });
            };
            video.addEventListener('play', () => { result.textContent += ':play:' + video.paused; });
            video.onplaying = () => { result.textContent += ':playing:' + video.readyState; };
            video.onpause = () => { result.textContent += ':pause:' + video.paused; };
            video.addEventListener('timeupdate', () => { result.textContent += ':time:' + video.currentTime; });
            video.addEventListener('ended', () => { result.textContent += ':ended:' + video.ended; });
            video.onerror = () => { result.textContent += ':error:' + video.duration; };
            </script>"#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (mut script, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let video = document.by_id("video").unwrap();
        let result = document.by_id("result").unwrap();
        let metadata = VideoPlaybackState {
            duration: 20.0,
            ready_state: 1,
            network_state: 2,
            ..VideoPlaybackState::default()
        };
        let playing = VideoPlaybackState {
            paused: false,
            ready_state: 4,
            network_state: 1,
            ..metadata
        };
        let ended = VideoPlaybackState {
            current_time: 20.0,
            paused: true,
            ended: true,
            ..playing
        };
        for (state, event) in [
            (metadata, VideoPlaybackEvent::LoadedMetadata),
            (playing, VideoPlaybackEvent::Play),
            (playing, VideoPlaybackEvent::Playing),
            (ended, VideoPlaybackEvent::TimeUpdate),
            (ended, VideoPlaybackEvent::Pause),
            (ended, VideoPlaybackEvent::Ended),
        ] {
            let (_, errors) =
                script.update_video_playback(&mut document, video, state, Some(event));
            assert!(errors.is_empty(), "{errors:?}");
        }
        assert!(script
            .update_video_playback(
                &mut document,
                result,
                metadata,
                Some(VideoPlaybackEvent::Play),
            )
            .1
            .is_empty());
        assert!(!script.host.video_playback.contains_key(&result));
        assert!(script
            .update_video_playback(
                &mut document,
                video,
                VideoPlaybackState::default(),
                Some(VideoPlaybackEvent::Error),
            )
            .1
            .is_empty());
        assert_eq!(
            document.text_content(result).as_deref(),
            Some(concat!(
                "0:NaN:true:false:0:0:capture:",
                "loadedmetadata:true:false:false:false:true:true:20:1:2:microtask:0:",
                "play:false:playing:4:time:20:pause:true:ended:true:error:NaN",
            )),
        );
    }

    #[test]
    fn changing_the_selected_source_clears_cached_state() {
        let mut document = Document::parse(
            br#"<video id="video"><source id="source" src="/movie.mp4"></video>
            <p id="result"></p><script>
            let video = document.getElementById('video');
            let source = document.getElementById('source');
            let result = document.getElementById('result');
            video.onloadedmetadata = () => {
                source.setAttribute('type', 'video/mp4');
                result.textContent = video.duration;
                source.setAttribute('SRC', '/replacement.mp4');
                result.textContent += ':' + video.duration;
            };
            video.onpause = () => {
                video.setAttribute('src', '/direct.mp4');
                result.textContent += ':' + video.duration;
                video.setAttribute('src', '/replacement.mp4');
            };
            video.onplaying = () => {
                video.removeAttribute('src');
                result.textContent += ':' + video.duration;
            };
            </script>"#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (mut script, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let video = document.by_id("video").unwrap();
        let state = VideoPlaybackState {
            duration: 15.0,
            ..VideoPlaybackState::default()
        };
        for event in [
            VideoPlaybackEvent::LoadedMetadata,
            VideoPlaybackEvent::Pause,
            VideoPlaybackEvent::Playing,
        ] {
            let (needs_paint, errors) =
                script.update_video_playback(&mut document, video, state, Some(event));
            assert!(needs_paint);
            assert!(errors.is_empty(), "{errors:?}");
        }
        assert_eq!(
            document
                .text_content(document.by_id("result").unwrap())
                .as_deref(),
            Some("15:NaN:NaN:15"),
        );
        let (needs_paint, errors) = script.update_video_playback(
            &mut document,
            video,
            state,
            Some(VideoPlaybackEvent::Ended),
        );
        assert!(!needs_paint);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn time_update_limit_keeps_state_and_other_events_available() {
        let mut document = Document::parse(
            br#"<video id="video"></video><p id="result"></p><script>
            let video = document.getElementById('video');
            let result = document.getElementById('result');
            video.ontimeupdate = () => { result.textContent += 'timeupdate:'; };
            video.onpause = () => { result.textContent += 'pause:' + video.currentTime; };
            video.onclick = () => { result.textContent += ':click'; };
            </script>"#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (mut script, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let video = document.by_id("video").unwrap();
        script.host.media_time_updates = MAX_MEDIA_TIME_UPDATES;
        let state = VideoPlaybackState {
            current_time: 42.0,
            ..VideoPlaybackState::default()
        };
        let (_, errors) = script.update_video_playback(
            &mut document,
            video,
            state,
            Some(VideoPlaybackEvent::TimeUpdate),
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            script.host.video_playback.get(&video).unwrap().current_time,
            42.0
        );
        let (_, errors) = script.update_video_playback(
            &mut document,
            video,
            state,
            Some(VideoPlaybackEvent::Pause),
        );
        assert!(errors.is_empty(), "{errors:?}");
        let (_, errors) = script.dispatch_click(&mut document, video, true);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            document
                .text_content(document.by_id("result").unwrap())
                .as_deref(),
            Some("pause:42:click"),
        );
    }

    #[test]
    fn script_detects_direct_video_capabilities() {
        let mut document = Document::parse(
            br#"<video id="existing"></video><p id="result"></p><script>
            let video = document.getElementById('existing');
            let audio = document.createElement('audio');
            let div = document.createElement('div');
            document.getElementById('result').textContent =
                (video instanceof window.HTMLVideoElement) + ':' +
                (video instanceof HTMLMediaElement) + ':' +
                (audio instanceof HTMLAudioElement) + ':' +
                (audio instanceof HTMLMediaElement) + ':' +
                (div instanceof HTMLMediaElement) + ':' +
                (typeof div.canPlayType) + ':' +
                (typeof HTMLMediaElement.prototype.canPlayType) + ':' +
                (video.NETWORK_EMPTY) + ':' +
                (audio.HAVE_FUTURE_DATA) + ':' +
                (HTMLMediaElement.HAVE_ENOUGH_DATA) + ':' +
                (video.canPlayType(' VIDEO/MP4 ')) + ':' +
                (video.canPlayType('video/mp4; codecs="avc1.42E01E, mp4a.40.2"')) + ':' +
                (video.canPlayType('video/quicktime')) + ':' +
                (video.canPlayType('video/x-m4v')) + ':' +
                (video.canPlayType('video/mp4; codecs="avc1.42E01E, opus"')) + ':' +
                (video.canPlayType('video/mp4; codecs=""')) + ':' +
                (video.canPlayType('video/webm')) + ':' +
                (video.canPlayType('application/vnd.apple.mpegurl')) + ':' +
                (video.canPlayType('application/dash+xml')) + ':' +
                (typeof window.MediaSource);
            </script>"#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (_, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            document
                .text_content(document.by_id("result").unwrap())
                .as_deref(),
            Some(
                "true:true:true:true:false:undefined:function:0:3:4:maybe:maybe:maybe:maybe::::::function"
            )
        );
    }
}
