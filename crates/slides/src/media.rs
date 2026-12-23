//! 音频和视频: a picture (the poster frame or a speaker icon) that carries a
//! media part, as PowerPoint 2010+ writes it — `a:videoFile`/`a:audioFile`
//! linking the part, and `p14:media` embedding it.

use crate::{Kind, Presentation, Shape};
use crate::xml::El;
use pureoffice_opc::{Rel, next_rel_id};

pub const MEDIA_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/media";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
pub(crate) const MEDIA_EXT: &str = "{DAA4B4D4-6D71-4841-9C94-3DA1FCF9C0EC}";

#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub video: bool,
    /// The media part (`ppt/media/media1.mp4`).
    pub part: String,
    /// Relationship ids: `a:videoFile`/`a:audioFile` r:link and `p14:media` r:embed.
    pub link: String,
    pub embed: String,
}

/// (content type, is video) of a media file extension this app inserts.
pub fn kind_of(ext: &str) -> Option<(&'static str, bool)> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "mp3" => ("audio/mpeg", false), "m4a" => ("audio/mp4", false), "wav" => ("audio/wav", false),
        "mp4" => ("video/mp4", true), "mov" => ("video/quicktime", true), "m4v" => ("video/mp4", true),
        _ => return None,
    })
}

/// The media of a `p:pic`, if it has some.
pub(crate) fn read(e: &El, rels: &[Rel]) -> Option<Media> {
    let nv = e.path(&["nvPicPr", "nvPr"])?;
    let (file, video) = nv.el("videoFile").map(|f| (f, true)).or_else(|| nv.el("audioFile").map(|f| (f, false)))?;
    let link = file.attr("r:link").unwrap_or("").to_string();
    let embed = nv.find("media").and_then(|m| m.attr("r:embed")).unwrap_or("").to_string();
    let target = |id: &str| rels.iter().find(|r| r.id == id && !r.external).map(|r| r.target.clone());
    let part = target(&embed).or_else(|| target(&link))?;
    Some(Media { video, part, link, embed })
}

/// `p:nvPr` content of a media picture.
pub(crate) fn nv_xml(m: &Media) -> String {
    format!(r#"<a:{}File r:link="{}"/><p:extLst><p:ext uri="{MEDIA_EXT}"><p14:media xmlns:p14="{P14}" r:embed="{}"/></p:ext></p:extLst>"#, if m.video { "video" } else { "audio" }, crate::xml::esc(&m.link), crate::xml::esc(&m.embed))
}

/// A plain poster: a dark frame with a play mark (video), or a speaker (audio).
pub fn poster_png(video: bool) -> Vec<u8> {
    let (w, h) = if video { (320u32, 180u32) } else { (96, 96) };
    let mut img = image::RgbaImage::new(w, h);
    let (cx, cy) = (w as f32 / 2., h as f32 / 2.);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let bg = if video { [32, 32, 32, 255] } else {
            // A rounded tile.
            let r = 18.;let (dx, dy) = ((fx - cx).abs() - (cx - r), (fy - cy).abs() - (cy - r));
            if dx > 0. && dy > 0. && dx * dx + dy * dy > r * r { [0, 0, 0, 0] } else { [68, 114, 196, 255] }
        };
        let s = h as f32 * 0.22;
        let mark = if video {
            // ▶ centred.
            let (u, v) = (fx - cx + s * 0.4, fy - cy);
            u >= 0. && u <= s * 1.4 && v.abs() <= (s * 1.4 - u) * 0.6
        } else {
            // Speaker: box + cone + two arcs.
            let (u, v) = (fx - cx + s * 0.9, fy - cy);
            let body = (0. ..=s * 0.45).contains(&u) && v.abs() <= s * 0.35;
            let cone = (s * 0.45..=s * 1.1).contains(&u) && v.abs() <= s * 0.35 + (u - s * 0.45) * 0.9;
            let d = ((u - s * 1.1).powi(2) + v * v).sqrt();
            let arc = u > s * 1.2 && v.abs() < (u - s * 1.1) * 1.2 && ((s * 0.5..s * 0.68).contains(&d) || (s * 0.95..s * 1.13).contains(&d));
            body || cone || arc
        };
        *p = image::Rgba(if mark { [255, 255, 255, 255] } else { bg });
    }
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

impl Presentation {
    /// Adds `bytes` (a media file of extension `ext`) to slide `ix` as a picture
    /// with `poster` (PNG) at `frame`; returns the new shape (not yet on the slide).
    pub fn media_shape(&mut self, ix: usize, id: u32, bytes: Vec<u8>, ext: &str, poster: Vec<u8>, frame: (i64, i64, i64, i64)) -> Option<Shape> {
        let (ct, video) = kind_of(ext)?;
        let ext = ext.to_ascii_lowercase();
        self.pkg.default_type(&ext, ct);
        let part = self.pkg.free_name("ppt/media", "media", &ext);
        self.pkg.put(&part, bytes, None);
        let sp = self.slides.get(ix)?.part.clone();
        let mut rels = self.pkg.rels(&sp);
        let link = next_rel_id(&rels);
        rels.push(Rel { id: link.clone(), kind: format!("{REL}/{}", if video { "video" } else { "audio" }), target: part.clone(), external: false });
        let embed = next_rel_id(&rels);
        rels.push(Rel { id: embed.clone(), kind: MEDIA_REL.into(), target: part.clone(), external: false });
        self.pkg.set_rels(&sp, &rels);
        let (image, rid) = self.add_image(ix, poster, "png");
        let mut s = Shape::new(id, &format!("{} {id}", if video { "Video" } else { "Audio" }), "rect", frame);
        s.kind = Kind::Picture;s.image = Some(image);s.embed = Some(rid);
        s.media = Some(Media { video, part, link, embed });
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_and_video_round_trip_with_their_parts() {
        let mut p = Presentation::new();p.slides[0].shapes.clear();
        let v = p.media_shape(0, 10, b"fake mp4 bytes".to_vec(), "mp4", poster_png(true), (100, 200, 3_000_000, 1_687_500)).unwrap();
        let a = p.media_shape(0, 11, b"ID3 fake mp3".to_vec(), "MP3", poster_png(false), (0, 0, 457_200, 457_200)).unwrap();
        p.slides[0].shapes = vec![v, a];p.slides[0].dirty = true;
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        let s = &back.slides[0].shapes;
        let (m0, m1) = (s[0].media.clone().unwrap(), s[1].media.clone().unwrap());
        assert!(m0.video && !m1.video);
        assert_eq!(back.media(&m0.part), Some(&b"fake mp4 bytes"[..]));
        assert_eq!(back.media(&m1.part), Some(&b"ID3 fake mp3"[..]));
        assert_eq!(back.pkg.content_type(&m0.part), Some("video/mp4"));
        assert_eq!(back.pkg.content_type(&m1.part), Some("audio/mpeg"));
        assert!(s[0].image.as_deref().and_then(|i| back.media(i)).is_some_and(|b| image::load_from_memory(b).is_ok()), "poster frame");
        let xml = back.pkg.text(&back.slides[0].part).unwrap();
        assert!(xml.contains("<a:videoFile r:link=") && xml.contains("<a:audioFile r:link=") && xml.contains("p14:media"), "{xml}");
        let rels = back.pkg.rels(&back.slides[0].part);
        assert!(rels.iter().any(|r| r.kind == MEDIA_REL) && rels.iter().any(|r| r.kind.ends_with("/video")) && rels.iter().any(|r| r.kind.ends_with("/audio")));
        // Moving it keeps the media.
        let mut q = back;q.slides[0].shapes[0].x += 12_700;q.slides[0].shapes[0].dirty = true;q.slides[0].dirty = true;
        let again = Presentation::open(&q.save().unwrap()).unwrap();
        assert_eq!(again.slides[0].shapes[0].media, q.slides[0].shapes[0].media);
        assert!(again.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i| i.en.contains("audio and video")));
    }

    #[test]
    fn posters_are_pngs_of_the_expected_size() {
        for (video, size) in [(true, (320, 180)), (false, (96, 96))] {
            let img = image::load_from_memory(&poster_png(video)).unwrap();
            assert_eq!((img.width(), img.height()), size);
        }
        assert_eq!(kind_of("MOV"), Some(("video/quicktime", true)));assert_eq!(kind_of("ogg"), None);
    }
}
