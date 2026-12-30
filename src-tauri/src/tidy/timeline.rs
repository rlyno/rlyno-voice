//! Hasil akhir: menyambung bagian yang dipertahankan, dan timeline XML untuk Premiere Pro dan
//! DaVinci Resolve yang menunjuk ke berkas asli, jadi videonya tidak dikompresi ulang.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Bagian yang dipertahankan, dari potongan yang aktif (boleh bertumpuk dan tidak urut).
pub fn keep_ranges(cuts: &[(f32, f32)], total: f32) -> Vec<(f32, f32)> {
    let mut cuts: Vec<(f32, f32)> =
        cuts.iter().map(|&(a, b)| (a.max(0.0), b.min(total))).filter(|(a, b)| a.is_finite() && b > a).collect();
    cuts.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out = Vec::new();
    let mut at = 0.0f32;
    for (a, b) in cuts {
        // Serpihan di antara dua potongan hanya terdengar sebagai klik.
        if a - at > 0.04 {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if total - at > 0.04 {
        out.push((at, total));
    }
    out
}

pub fn render(channels: &[Vec<f32>], rate: u32, keep: &[(f32, f32)]) -> Vec<Vec<f32>> {
    // Memudar 6 ms di setiap sambungan supaya tidak ada bunyi klik; panjangnya tetap sama dengan XML.
    let fade = (rate as f32 * 0.006) as usize;
    channels
        .iter()
        .map(|ch| {
            let mut out = Vec::new();
            for &(a, b) in keep {
                let at = |s: f32| ((s as f64 * rate as f64).round() as usize).min(ch.len());
                let (a, b) = (at(a), at(b));
                let base = out.len();
                out.extend_from_slice(&ch[a..b]);
                let n = fade.min((b - a) / 2);
                for i in 0..n {
                    let gain = i as f32 / n as f32;
                    if a > 0 {
                        out[base + i] *= gain;
                    }
                    if b < ch.len() {
                        let last = out.len() - 1 - i;
                        out[last] *= gain;
                    }
                }
            }
            out
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoInfo {
    pub fps: f64,
    pub width: u32,
    pub height: u32,
}

/// Membaca fps dan ukuran gambar langsung dari MP4/MOV. `None` untuk berkas tanpa video.
pub fn probe_video(path: &Path) -> Option<VideoInfo> {
    let mut file = File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let mut at = 0u64;
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head[..8]).ok()?;
        let mut size = u32::from_be_bytes(head[..4].try_into().ok()?) as u64;
        let mut skip = 8;
        if size == 1 {
            file.read_exact(&mut head[8..]).ok()?;
            size = u64::from_be_bytes(head[8..].try_into().ok()?);
            skip = 16;
        } else if size == 0 {
            size = end - at;
        }
        if size < skip {
            return None;
        }
        if &head[4..8] == b"moov" {
            // Daftar isi video berjam-jam pun hanya beberapa MB.
            if size > 256 * 1024 * 1024 {
                return None;
            }
            let mut moov = Vec::new();
            file.take(size - skip).read_to_end(&mut moov).ok()?;
            return boxes(&moov).filter(|(k, _)| k == b"trak").find_map(|(_, trak)| video_track(trak));
        }
        at = at.checked_add(size)?;
    }
    None
}

fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let size = if size == 0 { data.len() } else { size };
        let kind = data.get(4..8)?;
        let body = data.get(8..size)?;
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| *k == kind).map(|(_, body)| body)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn video_track(trak: &[u8]) -> Option<VideoInfo> {
    let mdia = child(trak, b"mdia")?;
    if child(mdia, b"hdlr")?.get(8..12)? != b"vide" {
        return None;
    }
    let mdhd = child(mdia, b"mdhd")?;
    let timescale = u32_at(mdhd, if mdhd.first()? == &1 { 20 } else { 12 })? as f64;
    let stts = child(child(child(mdia, b"minf")?, b"stbl")?, b"stts")?;
    let (mut frames, mut ticks) = (0f64, 0f64);
    for i in 0..u32_at(stts, 4)? as usize {
        let count = u32_at(stts, 8 + i * 8)? as f64;
        frames += count;
        ticks += count * u32_at(stts, 12 + i * 8)? as f64;
    }
    let tkhd = child(trak, b"tkhd")?;
    let (mut width, mut height) = (u32_at(tkhd, tkhd.len().checked_sub(8)?)? >> 16, u32_at(tkhd, tkhd.len() - 4)? >> 16);
    // Video HP tegak disimpan rebah dengan matriks putar 90°.
    let matrix = tkhd.len().checked_sub(44)?;
    if u32_at(tkhd, matrix)? == 0 && u32_at(tkhd, matrix + 4)? != 0 {
        std::mem::swap(&mut width, &mut height);
    }
    (ticks > 0.0 && timescale > 0.0 && width > 0).then(|| VideoInfo { fps: frames * timescale / ticks, width, height })
}

/// fps bulat dan penanda NTSC (29,97 dan sejenisnya). HP merekam dengan fps sedikit berubah-ubah.
fn timebase(fps: f64) -> (u32, bool, f64) {
    [(24, true), (24, false), (25, false), (30, true), (30, false), (50, false), (60, true), (60, false), (120, false)]
        .into_iter()
        .map(|(base, ntsc)| (base, ntsc, if ntsc { base as f64 * 1000.0 / 1001.0 } else { base as f64 }))
        .min_by(|a, b| (a.2 - fps).abs().total_cmp(&(b.2 - fps).abs()))
        .unwrap()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if text.starts_with('/') { "file://localhost" } else { "file://localhost/" });
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' | b':' => url.push(b as char),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// Final Cut Pro 7 XML, format timeline yang diimpor Premiere Pro dan DaVinci Resolve.
pub fn to_xml(source: &Path, video: Option<VideoInfo>, rate: u32, channels: usize, total: f32, keep: &[(f32, f32)]) -> String {
    let (base, ntsc, fps) = timebase(video.map_or(30.0, |v| v.fps));
    let frame = |secs: f32| (secs as f64 * fps).round() as u64;
    let rate_xml = format!("<rate><timebase>{base}</timebase><ntsc>{}</ntsc></rate>", if ntsc { "TRUE" } else { "FALSE" });
    let name = escape(&source.file_name().unwrap_or_default().to_string_lossy());
    let length = frame(total);
    let sample = |w: u32, h: u32| {
        format!("<samplecharacteristics>{rate_xml}<width>{w}</width><height>{h}</height></samplecharacteristics>")
    };
    let sound = format!("<samplecharacteristics><depth>16</depth><samplerate>{rate}</samplerate></samplecharacteristics>");
    let channels = channels.clamp(1, 2);
    let full_file = format!(
        "<file id=\"file-1\"><name>{name}</name><pathurl>{}</pathurl>{rate_xml}<duration>{length}</duration><media>{}<audio>{sound}<channelcount>{channels}</channelcount></audio></media></file>",
        escape(&file_url(source)),
        video.map(|v| format!("<video>{}</video>", sample(v.width, v.height))).unwrap_or_default(),
    );

    // Dibulatkan ke bingkai sekali saja, supaya gambar dan suara tidak pernah bergeser.
    let mut spans = Vec::new();
    let mut at = 0;
    for &(a, b) in keep {
        let (a, b) = (frame(a), frame(b).min(length));
        if b > a {
            spans.push((at, at + b - a, a, b));
            at += b - a;
        }
    }
    let mut file_written = false;
    let mut track = |media: &str, index: usize| -> String {
        let mut out = String::from("<track>");
        for (n, (start, end, from, to)) in spans.iter().enumerate() {
            let file = if file_written { "<file id=\"file-1\"/>" } else { full_file.as_str() };
            let links: String = video
                .iter()
                .map(|_| ("video", 1))
                .chain((1..=channels).map(|c| ("audio", c)))
                .map(|(m, i)| {
                    format!(
                        "<link><linkclipref>{m}-{i}-{n}</linkclipref><mediatype>{m}</mediatype><trackindex>{i}</trackindex><clipindex>{}</clipindex></link>",
                        n + 1
                    )
                })
                .collect();
            out.push_str(&format!(
                "<clipitem id=\"{media}-{index}-{n}\"><name>{name}</name><duration>{length}</duration>{rate_xml}<start>{start}</start><end>{end}</end><in>{from}</in><out>{to}</out>{file}<sourcetrack><mediatype>{media}</mediatype><trackindex>{index}</trackindex></sourcetrack>{links}</clipitem>\n"
            ));
            file_written = true;
        }
        out.push_str("</track>");
        out
    };
    let picture = video
        .map(|v| format!("<video><format>{}</format>{}</video>", sample(v.width, v.height), track("video", 1)))
        .unwrap_or_default();
    let audio: String = (1..=channels).map(|c| track("audio", c)).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"5\"><sequence id=\"sequence-1\"><name>{name} (rapi)</name><duration>{at}</duration>{rate_xml}<media>{picture}<audio><format>{sound}</format>{audio}</audio></media></sequence></xmeml>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_cuts_are_joined() {
        let keep = keep_ranges(&[(5.0, 6.0), (1.0, 2.0), (1.5, 3.0), (3.02, 4.0), (9.0, 99.0)], 10.0);
        assert_eq!(keep, [(0.0, 1.0), (4.0, 5.0), (6.0, 9.0)]);
        assert_eq!(keep_ranges(&[], 10.0), [(0.0, 10.0)]);
        assert!(keep_ranges(&[(0.0, 10.0)], 10.0).is_empty());
    }

    #[test]
    fn render_keeps_only_wanted_audio_without_clicks() {
        let ch: Vec<f32> = (0..4000).map(|i| if (1000..2000).contains(&i) { 0.9 } else { 0.2 }).collect();
        let out = render(&[ch.clone(), ch], 1000, &[(0.0, 1.0), (2.0, 4.0)]);
        assert_eq!((out.len(), out[0].len()), (2, 3000));
        assert!(out[0].iter().all(|s| *s <= 0.2));
        assert!(out[0][999].abs() < 0.01 && out[0][1000].abs() < 0.01);
        assert_eq!((out[0][0], out[0][2999]), (0.2, 0.2));
    }

    #[test]
    fn xml_clips_are_contiguous_and_escaped() {
        let info = VideoInfo { fps: 29.97, width: 1080, height: 1920 };
        let xml = to_xml(Path::new("/Users/r/Video & Suara/uji 1.mov"), Some(info), 48_000, 2, 10.0, &[(0.0, 1.0), (4.0, 6.0)]);
        assert!(xml.contains("<ntsc>TRUE</ntsc>") && xml.contains("<name>uji 1.mov</name>"));
        assert!(xml.contains("file://localhost/Users/r/Video%20%26%20Suara/uji%201.mov"));
        assert!(xml.contains("<start>30</start><end>90</end><in>120</in><out>180</out>"));
        assert_eq!(xml.matches("<clipitem ").count(), 6);
        assert_eq!(xml.matches("<pathurl>").count(), 1);
        let sound = to_xml(Path::new("/a.wav"), None, 48_000, 1, 10.0, &[(0.0, 1.0)]);
        assert!(!sound.contains("<video>") && sound.matches("<clipitem ").count() == 1);
    }

    /// Satu kotak MP4: ukuran, jenis, isi.
    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }

    #[test]
    fn reads_fps_and_portrait_size_from_mp4() {
        let words = |v: &[u32]| v.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
        let mut tkhd = vec![0u8; 40];
        // Matriks putar 90°, lalu 1920x1080.
        tkhd.extend(words(&[0, 0x10000, 0, 0xFFFF0000, 0, 0, 0, 0, 0x40000000, 1920 << 16, 1080 << 16]));
        let stts = mp4_box(b"stts", &words(&[0, 1, 60, 1001]));
        let mdia = [
            mp4_box(b"mdhd", &words(&[0, 0, 0, 30_000, 60_060, 0])),
            mp4_box(b"hdlr", &[&[0u8; 8][..], b"vide", &[0u8; 12]].concat()),
            mp4_box(b"minf", &mp4_box(b"stbl", &stts)),
        ]
        .concat();
        let trak = [mp4_box(b"tkhd", &tkhd), mp4_box(b"mdia", &mdia)].concat();
        let file = [mp4_box(b"ftyp", b"isom"), mp4_box(b"mdat", &[0; 99]), mp4_box(b"moov", &mp4_box(b"trak", &trak))].concat();
        let path = std::env::temp_dir().join(format!("rlyno-probe-{}.mp4", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let info = probe_video(&path).unwrap();
        assert!((info.fps - 29.97).abs() < 0.01);
        assert_eq!((info.width, info.height), (1080, 1920));
        // Berkas terpotong tidak boleh membuat aplikasi berhenti.
        for cut in 0..file.len() {
            std::fs::write(&path, &file[..cut]).unwrap();
            let _ = probe_video(&path);
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// `RAPIKAN_VIDEO=/path/a.mp4:/path/b.mov cargo test --lib real_video -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_video() {
        for path in std::env::var("RAPIKAN_VIDEO").expect("isi RAPIKAN_VIDEO").split(':') {
            println!("{path}: {:?}", probe_video(path.as_ref()));
        }
    }
}
