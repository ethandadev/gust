use super::dom::Document;

pub(super) struct VideoSource<'a> {
    pub src: &'a str,
    pub muted: bool,
    pub controls: bool,
}

pub(super) fn direct_source(document: &Document, id: usize) -> Option<VideoSource<'_>> {
    let node = document.node(id)?;
    if node.name() != "video" {
        return None;
    }
    let src = match node.attribute("src") {
        Some(src) => direct_url(src),
        None => node.children.iter().find_map(|&child| {
            let source = document.node(child)?;
            if source.name() != "source"
                || !source.attribute("type").is_none_or(is_direct_video_type)
            {
                return None;
            }
            direct_url(source.attribute("src")?)
        }),
    }?;
    Some(VideoSource {
        src,
        muted: node.attribute("muted").is_some(),
        controls: node.attribute("controls").is_some(),
    })
}

fn is_direct_video_type(value: &str) -> bool {
    let mime = value.split_once(';').map_or(value, |(mime, _)| mime).trim();
    ["", "video/mp4", "video/quicktime", "video/x-m4v"]
        .iter()
        .any(|candidate| mime.eq_ignore_ascii_case(candidate))
}

fn direct_url(src: &str) -> Option<&str> {
    let src = src.trim();
    if src.is_empty()
        || src.len() > 8192
        || src.starts_with(['#', '?'])
        || src
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return None;
    }
    // The browser process resolves references and validates the final HTTPS URL.
    let path_start = src.split(['/', '?', '#']).next()?;
    if let Some((scheme, _)) = path_start.split_once(':') {
        if !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
    }
    Some(src)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_a_direct_source_and_keeps_the_video_attributes() {
        let document = Document::parse(
            br#"
            <video id="direct" src="/direct.mp4" muted controls="false">
                <source src="/unused.mp4">
            </video>
            <video id="child">
                <source src="/manifest.m3u8" type="application/vnd.apple.mpegurl">
                <source src="javascript:bad" type="video/mp4">
                <source src="/child.mp4" type='VIDEO/MP4; codecs="avc1.42E01E"'>
            </video>
            <video id="rejected" src="blob:https://example.test/movie">
                <source src="/unused.mp4">
            </video>
        "#,
        )
        .unwrap();

        let direct = direct_source(&document, document.by_id("direct").unwrap()).unwrap();
        assert_eq!(direct.src, "/direct.mp4");
        assert!(direct.controls && direct.muted);

        let child = direct_source(&document, document.by_id("child").unwrap()).unwrap();
        assert_eq!(child.src, "/child.mp4");
        assert!(!child.controls && !child.muted);

        assert!(direct_source(&document, document.by_id("rejected").unwrap()).is_none());
    }
}
