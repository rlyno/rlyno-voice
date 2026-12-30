//! Mencari bagian yang bisa dibuang dari rekaman mentah: jeda, "eee/emm", pengulangan, dan kalimat
//! yang diulang. Murni perhitungan atas energi suara dan transkrip, jadi bisa diuji tanpa model.

use serde::{Deserialize, Serialize};

pub const RATE: usize = 16_000;
const FRAME: usize = RATE / 100;
const FRAME_SECS: f32 = 0.01;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

/// Kata dengan waktu mentah dari Whisper. Waktu DTW sebuah token jatuh sedikit sebelum token itu
/// selesai diucapkan, bukan saat mulai.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedWord {
    pub text: String,
    /// Waktu token pertama dan token terakhir kata ini.
    pub first: f32,
    pub last: f32,
}

/// Jarak rata-rata dari waktu DTW token terakhir ke akhir kata, diukur pada kata yang batasnya diketahui.
const DTW_LEAD: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CutKind {
    /// Jeda tanpa suara.
    Silence,
    /// "eee", "emm", "anu".
    Filler,
    /// Ada suara, tapi tidak ada kata di transkrip. Whisper sering melewatkan "eee".
    Sound,
    /// Kata atau frasa yang diucapkan dua kali berturut-turut.
    Repeat,
    /// Kalimat yang gagal lalu diulang; pengambilan terakhir yang dipertahankan.
    Retake,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cut {
    pub start: f32,
    pub end: f32,
    pub kind: CutKind,
    /// `false`: perlu diperiksa pengguna, ditandai dengan warna lain.
    pub sure: bool,
    /// Langsung dipotong, atau hanya disarankan.
    pub on: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    /// Jeda yang lebih panjang dari ini dipotong.
    pub min_pause: f32,
    pub silence: bool,
    pub fillers: bool,
    pub repeats: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { min_pause: 0.7, silence: true, fillers: true, repeats: true }
    }
}

/// Peta bersuara/hening per 10 ms.
pub struct Activity {
    db: Vec<f32>,
    voiced: Vec<bool>,
}

fn index(secs: f32) -> usize {
    (secs / FRAME_SECS).round().max(0.0) as usize
}

impl Activity {
    pub fn new(mono16k: &[f32]) -> Self {
        let db: Vec<f32> = mono16k
            .chunks(FRAME)
            .map(|f| 10.0 * (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32 + 1e-10).log10())
            .collect();
        let mut sorted = db.clone();
        sorted.sort_by(f32::total_cmp);
        let at = |q: f32| sorted.get(((sorted.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(-100.0);
        let (floor, speech) = (at(0.05), at(0.95));
        // Di antara dasar bising dan suara, tapi tidak pernah lebih dari 30 dB di bawah suara.
        let threshold = (floor + 0.35 * (speech - floor)).max(speech - 30.0).max(-60.0);
        let mut voiced: Vec<bool> = db.iter().map(|&v| v > threshold).collect();
        // Letupan konsonan (p, t, k) membuat celah pendek di dalam kata; bunyi klik bukan suara.
        fill_runs(&mut voiced, false, 12);
        fill_runs(&mut voiced, true, 6);
        Self { db, voiced }
    }

    pub fn duration(&self) -> f32 {
        self.voiced.len() as f32 * FRAME_SECS
    }

    /// Rentang (mulai, selesai) dalam detik dengan nilai `voiced` tertentu.
    fn runs(&self, voiced: bool) -> Vec<(f32, f32)> {
        runs(&self.voiced, voiced).into_iter().map(|(a, b)| (a as f32 * FRAME_SECS, b as f32 * FRAME_SECS)).collect()
    }

    /// Titik paling pelan di sekitar `secs`, supaya potongan tidak jatuh di tengah bunyi.
    fn quietest(&self, secs: f32, reach: f32) -> f32 {
        let from = index(secs - reach).min(self.db.len());
        let to = (index(secs + reach) + 1).min(self.db.len());
        (from..to)
            .min_by(|&a, &b| self.db[a].total_cmp(&self.db[b]))
            .map(|i| i as f32 * FRAME_SECS)
            .unwrap_or(secs)
    }

    /// Batas potongan untuk transkripsi, selalu di dalam jeda bila ada, paling panjang `max_secs`.
    pub fn chunks(&self, max_secs: f32) -> Vec<(f32, f32)> {
        let speech = self.runs(true);
        let (Some(first), Some(last)) = (speech.first(), speech.last()) else {
            return Vec::new();
        };
        let end = (last.1 + 0.2).min(self.duration());
        let mut start = (first.0 - 0.2).max(0.0);
        let silences = self.runs(false);
        let mut out = Vec::new();
        while end - start > max_secs {
            let cut = silences
                .iter()
                .filter(|(a, b)| (a + b) / 2.0 > start + max_secs * 0.4 && (a + b) / 2.0 < start + max_secs)
                .max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0)))
                .map(|(a, b)| (a + b) / 2.0)
                .unwrap_or_else(|| self.quietest(start + max_secs - 1.0, 0.9));
            out.push((start, cut));
            start = cut;
        }
        out.push((start, end));
        out
    }

    /// Rentang bersuara yang memuat `at`, atau yang baru saja selesai sebelum `at`.
    fn sound_at(&self, sounds: &[(f32, f32)], at: f32) -> Option<(f32, f32)> {
        sounds
            .iter()
            .copied()
            .find(|&(a, b)| at >= a && at < b)
            .or_else(|| sounds.iter().rev().copied().find(|&(_, b)| b <= at && at - b < 0.25))
            .or_else(|| sounds.iter().copied().find(|&(a, _)| a > at && a - at < 0.25))
    }

    /// Menentukan awal dan akhir setiap kata. Kata mulai di awal bunyinya bila ada jeda sebelumnya,
    /// atau tepat saat kata sebelumnya selesai bila keduanya tersambung.
    pub fn place_words(&self, timed: &[TimedWord]) -> Vec<Word> {
        let sounds = self.runs(true);
        let mut words: Vec<Word> = Vec::with_capacity(timed.len());
        let mut previous = 0.0f32;
        for (i, w) in timed.iter().enumerate() {
            let next = timed.get(i + 1).map_or(self.duration(), |n| n.first);
            let mut start = previous;
            if let Some((a, _)) = self.sound_at(&sounds, w.first) {
                start = start.max(a);
            }
            // Token terakhir bisa jatuh di bunyi lain kalau kata itu punya celah di tengah.
            let mut end = w.last + DTW_LEAD;
            if let Some((_, b)) = self.sound_at(&sounds, w.last) {
                // Bunyi yang segera berakhir adalah akhir kata ini, bukan kata baru.
                if end > b || b - end < 0.15 {
                    end = b;
                }
            }
            end = end.min((next - 0.02).max(w.last)).max(start + 0.05);
            // Kata yang terlalu panjang menyembunyikan "eee" yang dilewatkan transkrip.
            let letters = w.text.chars().filter(|c| c.is_alphanumeric()).count() as f32;
            start = start.max(end - (0.35 + 0.13 * letters)).min(w.first.max(previous));
            words.push(Word { text: w.text.clone(), start, end });
            previous = end;
        }
        words
    }
}

fn runs(flags: &[bool], value: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &f) in flags.iter().chain(std::iter::once(&!value)).enumerate() {
        match (f == value, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn fill_runs(flags: &mut [bool], value: bool, shorter_than: usize) {
    let len = flags.len();
    for (a, b) in runs(flags, value) {
        if b - a < shorter_than && a > 0 && b < len {
            flags[a..b].fill(!value);
        }
    }
}

/// Huruf kecil, tanpa tanda baca. Tanda hubung dipertahankan: "jalan-jalan" satu kata.
fn normalize(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == '-').collect::<String>().trim_matches('-').to_string()
}

fn squeeze(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// Bunyi yang tidak pernah berarti apa-apa.
fn is_hesitation(word: &str) -> bool {
    let long = word.chars().count() >= 3;
    match squeeze(word).as_str() {
        "e" | "a" | "m" | "eh" | "ah" | "oh" => long && word != "ahh" && word != "ohh",
        "em" | "ehm" | "hm" | "um" | "uh" | "uhm" | "mh" => true,
        _ => false,
    }
}

/// Kata yang sering menjadi pengisi, tapi juga punya arti biasa. Hanya disarankan.
const MAYBE_FILLERS: &[&[&str]] = &[
    &["apa", "namanya"],
    &["apa", "ya"],
    &["apa", "tuh"],
    &["anu"],
    &["gitu"],
    &["gitu", "ya"],
    &["kayak"],
    &["eh"],
];

/// Kata tugas tidak pernah direduplikasi, jadi "yang yang" pasti terbata. "orang orang" belum tentu.
const FUNCTION_WORDS: &[&str] = &[
    "yang", "di", "ke", "dari", "dan", "atau", "itu", "ini", "untuk", "dengan", "karena", "kalau", "jadi", "saya",
    "aku", "kita", "kami", "kamu", "dia", "mereka", "adalah", "akan", "sudah", "bisa", "mau", "ada", "pada", "nah",
    "terus", "tapi", "supaya", "biar", "juga", "nggak", "gak", "tidak", "bahwa", "the", "a", "to", "and", "i", "of",
];

/// Ucapan pembicara saat hendak mengulang.
const RESTART_WORDS: &[&str] =
    &["ulang", "ulangi", "salah", "maaf", "sori", "sorry", "eh", "lagi", "ya", "oke", "bentar", "sebentar", "saya", "aku"];

/// Jumlah langkah penyuntingan antar dua urutan kata.
fn distance(a: &[&str], b: &[&str]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// Kemiripan `attempt` dengan awal `retake`. Percobaan yang gagal biasanya berhenti di tengah.
fn prefix_similarity(attempt: &[&str], retake: &[&str]) -> f32 {
    let n = attempt.len();
    (n.saturating_sub(1)..=(n + 1).min(retake.len()))
        .filter(|&k| k > 0 && k <= retake.len())
        .map(|k| 1.0 - distance(attempt, &retake[..k]) as f32 / n.max(k) as f32)
        .fold(0.0, f32::max)
}

pub fn detect(activity: &Activity, words: &[Word], options: &Options) -> Vec<Cut> {
    let mut cuts = Vec::new();
    if options.repeats {
        cuts.extend(repeats(words));
        cuts.extend(retakes(words));
    }
    if options.fillers {
        cuts.extend(fillers(words));
        cuts.extend(loose_sounds(activity, words));
    }
    for cut in &mut cuts {
        // Tepi potongan digeser ke titik terpelan di dekatnya.
        let (start, end) = (activity.quietest(cut.start, 0.05), activity.quietest(cut.end, 0.05));
        if end - start > 0.05 {
            (cut.start, cut.end) = (start, end);
        }
    }
    if options.silence {
        cuts.extend(silences(activity, options.min_pause));
    }
    tidy(cuts)
}

fn silences(activity: &Activity, min_pause: f32) -> Vec<Cut> {
    let total = activity.duration();
    // Sisa jeda di kedua sisi, supaya kalimat tetap bernapas.
    let keep = (min_pause * 0.25).clamp(0.08, 0.2);
    activity
        .runs(false)
        .into_iter()
        .filter(|(a, b)| b - a >= min_pause)
        .map(|(a, b)| Cut {
            start: if a <= 0.0 { 0.0 } else { a + keep },
            end: if b >= total - FRAME_SECS { total } else { b - keep },
            kind: CutKind::Silence,
            sure: true,
            on: true,
        })
        .filter(|c| c.end > c.start)
        .collect()
}

fn fillers(words: &[Word]) -> Vec<Cut> {
    let norm: Vec<String> = words.iter().map(|w| normalize(&w.text)).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if is_hesitation(&norm[i]) {
            out.push(Cut { start: words[i].start, end: words[i].end, kind: CutKind::Filler, sure: true, on: true });
            i += 1;
            continue;
        }
        let phrase = MAYBE_FILLERS
            .iter()
            .filter(|p| norm[i..].len() >= p.len() && p.iter().zip(&norm[i..]).all(|(a, b)| a == b))
            .map(|p| p.len())
            .max();
        if let Some(n) = phrase {
            out.push(Cut {
                start: words[i].start,
                end: words[i + n - 1].end,
                kind: CutKind::Filler,
                sure: false,
                on: false,
            });
        }
        i += phrase.unwrap_or(1);
    }
    out
}

/// Suara yang tidak ditempati kata mana pun. Yang pendek dan berdiri sendiri di antara jeda langsung
/// dipotong. Yang menempel pada kata mungkin bagian dari kata itu, dan yang panjang mungkin ucapan yang
/// terlewat oleh transkrip, jadi keduanya hanya disarankan.
fn loose_sounds(activity: &Activity, words: &[Word]) -> Vec<Cut> {
    let mut free = activity.voiced.clone();
    for w in words {
        let (a, b) = (index(w.start - 0.06).min(free.len()), index(w.end + 0.1).min(free.len()));
        free[a..b.max(a)].fill(false);
    }
    let quiet = |i: Option<usize>| i.and_then(|i| activity.voiced.get(i)).map_or(true, |v| !v);
    runs(&free, true)
        .into_iter()
        .filter(|(a, b)| b - a >= 22)
        .map(|(a, b)| Cut {
            start: a as f32 * FRAME_SECS,
            end: b as f32 * FRAME_SECS,
            kind: CutKind::Sound,
            sure: false,
            on: b - a <= 90 && quiet(a.checked_sub(1)) && quiet(Some(b)),
        })
        .collect()
}

/// "saya mau saya mau bahas": ucapan pertama dipotong sampai pengulangannya mulai.
fn repeats(words: &[Word]) -> Vec<Cut> {
    // "eee" di antara dua ucapan tidak boleh menyembunyikan pengulangannya.
    let spoken: Vec<(usize, String)> = words
        .iter()
        .enumerate()
        .map(|(i, w)| (i, normalize(&w.text)))
        .filter(|(_, n)| !n.is_empty() && !is_hesitation(n))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < spoken.len() {
        let longest = (1..=12usize.min((spoken.len() - i) / 2))
            .rev()
            .find(|&n| (0..n).all(|k| spoken[i + k].1 == spoken[i + n + k].1));
        let Some(n) = longest else {
            i += 1;
            continue;
        };
        let first = &words[spoken[i].0];
        let last = &words[spoken[i + n - 1].0];
        let again = &words[spoken[i + n].0];
        // Satu kata isi yang diulang tanpa jeda bisa jadi kata ulang: "orang orang", "pelan pelan".
        let stutter = n > 1 || FUNCTION_WORDS.contains(&spoken[i].1.as_str());
        let paused = again.start - last.end > 0.3;
        // Angka yang diulang ("dua dua") dan penegasan panjang jarang salah ucap.
        let number = spoken[i].1.chars().all(|c| c.is_ascii_digit());
        if again.start - first.start < 20.0 {
            out.push(Cut {
                start: first.start,
                end: again.start,
                kind: CutKind::Repeat,
                sure: stutter && !number,
                on: (stutter || paused) && !number,
            });
        }
        i += n;
    }
    out
}

/// Kalimat dipisah oleh tanda baca atau jeda.
fn phrases(words: &[Word]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..words.len() {
        let ends = words[i].text.ends_with(['.', '?', '!', '…']);
        let gap = words.get(i + 1).map_or(true, |n| n.start - words[i].end > 0.45);
        if ends || gap {
            out.push((start, i + 1));
            start = i + 1;
        }
    }
    out
}

fn retakes(words: &[Word]) -> Vec<Cut> {
    let norm: Vec<String> = words.iter().map(|w| normalize(&w.text)).collect();
    let spoken = |range: (usize, usize)| -> Vec<&str> {
        norm[range.0..range.1].iter().map(String::as_str).filter(|w| !w.is_empty() && !is_hesitation(w)).collect()
    };
    let phrases = phrases(words);
    let mut out = Vec::new();
    for (i, &range) in phrases.iter().enumerate() {
        let attempt = spoken(range);
        if attempt.len() < 3 {
            continue;
        }
        let start = words[range.0].start;
        // Pengambilan terakhir yang mirip yang dipertahankan.
        let best = phrases[i + 1..]
            .iter()
            .take(4)
            .filter(|next| words[next.0].start - start < 45.0)
            .enumerate()
            .filter_map(|(k, &(from, _))| {
                // Pengulangan boleh terbagi dalam beberapa potongan karena jeda.
                let ahead = spoken((from, (from + attempt.len() * 2 + 4).min(words.len())));
                let score = prefix_similarity(&attempt, &ahead);
                let between = &phrases[i + 1..i + 1 + k];
                let restart = between.iter().any(|&p| {
                    let said = spoken(p);
                    said.len() <= 5 && said.iter().all(|w| RESTART_WORDS.contains(w))
                });
                (score >= if restart { 0.6 } else { 0.7 }).then_some((from, score, k == 0 || restart))
            })
            .last();
        if let Some((from, score, near)) = best {
            out.push(Cut {
                start,
                end: words[from].start,
                kind: CutKind::Retake,
                sure: score >= 0.85 && near,
                on: true,
            });
        }
    }
    out
}

/// Mengurutkan, menggabungkan pengulangan yang bertumpuk, dan membuang potongan kecil yang sudah
/// berada di dalam potongan aktif yang lebih besar.
fn tidy(mut cuts: Vec<Cut>) -> Vec<Cut> {
    let speech = |k: CutKind| matches!(k, CutKind::Repeat | CutKind::Retake);
    cuts.sort_by(|a, b| a.start.total_cmp(&b.start).then(b.end.total_cmp(&a.end)));
    let mut merged: Vec<Cut> = Vec::new();
    for cut in cuts {
        if speech(cut.kind) && cut.on {
            if let Some(big) = merged.iter_mut().rev().find(|c| c.on && speech(c.kind) && cut.start < c.end - 0.02) {
                if cut.end > big.end {
                    big.end = cut.end;
                    big.sure &= cut.sure;
                    big.kind = CutKind::Retake;
                }
                continue;
            }
        }
        merged.push(cut);
    }
    let big: Vec<(f32, f32)> = merged.iter().filter(|c| c.on && speech(c.kind)).map(|c| (c.start, c.end)).collect();
    merged.retain(|c| {
        !big.iter().any(|&(a, b)| c.start >= a - 0.02 && c.end <= b + 0.02 && (c.end - c.start) < (b - a) - 0.01)
    });
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "kata@mulai" atau "kata@mulai-selesai"; tanpa selesai, kata berlangsung 0,3 detik.
    fn words(spec: &str) -> Vec<Word> {
        spec.split_whitespace()
            .map(|w| {
                let (text, time) = w.split_once('@').unwrap();
                let (start, end) = match time.split_once('-') {
                    Some((a, b)) => (a.parse().unwrap(), b.parse().unwrap()),
                    None => (time.parse::<f32>().unwrap(), time.parse::<f32>().unwrap() + 0.3),
                };
                Word { text: text.into(), start, end }
            })
            .collect()
    }

    /// Kata berurutan setiap 0,35 detik mulai dari `at`.
    fn say(at: f32, text: &str) -> Vec<Word> {
        text.split_whitespace()
            .enumerate()
            .map(|(i, t)| Word { text: t.into(), start: at + i as f32 * 0.35, end: at + i as f32 * 0.35 + 0.3 })
            .collect()
    }

    /// Nada 180 Hz di rentang yang diberikan, bising pelan di luar itu.
    fn audio(total: f32, sounds: &[(f32, f32)]) -> Vec<f32> {
        (0..(total * RATE as f32) as usize)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let noise = ((i * 7919) % 1000) as f32 / 1000.0 * 0.002;
                let on = sounds.iter().any(|&(a, b)| t >= a && t < b);
                noise + if on { 0.3 * (2.0 * std::f32::consts::PI * 180.0 * t).sin() } else { 0.0 }
            })
            .collect()
    }

    #[test]
    fn long_pause_is_cut_but_keeps_breathing_room() {
        let act = Activity::new(&audio(6.0, &[(0.0, 2.0), (4.0, 6.0)]));
        let cuts = silences(&act, 0.7);
        assert_eq!(cuts.len(), 1);
        assert!((cuts[0].start - 2.175).abs() < 0.03 && (cuts[0].end - 3.825).abs() < 0.03, "{cuts:?}");
        assert!(silences(&act, 2.5).is_empty());
    }

    #[test]
    fn hesitations_are_sure_and_meaningful_words_only_suggested() {
        let cuts = fillers(&words("Eee,@0 jadi@1 emm@2 anu@3 apa@4 ya@4.3 ada@5 e@6 oh@7 em@8 mama@9"));
        let sure: Vec<f32> = cuts.iter().filter(|c| c.sure).map(|c| c.start).collect();
        assert_eq!(sure, [0.0, 2.0, 8.0]);
        let maybe: Vec<f32> = cuts.iter().filter(|c| !c.sure).map(|c| c.start).collect();
        assert_eq!(maybe, [3.0, 4.0]);
        assert!(cuts.iter().filter(|c| !c.sure).all(|c| !c.on));
    }

    #[test]
    fn sound_without_words_is_found() {
        // "eee" di 2,0–2,5 tidak ada di transkrip.
        let act = Activity::new(&audio(5.0, &[(0.5, 1.5), (2.0, 2.5), (3.0, 4.5)]));
        let cuts = loose_sounds(&act, &words("halo@0.5-1.5 semuanya@3.0-4.5"));
        assert_eq!(cuts.len(), 1);
        assert!((cuts[0].start - 2.0).abs() < 0.05 && (cuts[0].end - 2.5).abs() < 0.05);
        assert!(cuts[0].on && !cuts[0].sure);
    }

    #[test]
    fn stutter_is_cut_but_reduplication_is_kept() {
        let cut = |t: &str| repeats(&say(0.0, t));
        let stutter = cut("saya saya mau cerita");
        assert_eq!(stutter.len(), 1);
        assert!(stutter[0].on && stutter[0].sure && (stutter[0].end - 0.35).abs() < 1e-4);
        assert!(cut("banyak orang orang datang").iter().all(|c| !c.on));
        assert!(cut("kita jalan-jalan ke pantai").is_empty());
        assert!(cut("nomornya 2 2 5").iter().all(|c| !c.on));
        let phrase = cut("hari ini kita hari ini kita bahas kopi");
        assert_eq!(phrase.len(), 1);
        assert!(phrase[0].sure && (phrase[0].end - 1.05).abs() < 1e-4);
        assert_eq!(cut("saya eee saya mau").len(), 1);
    }

    #[test]
    fn last_take_wins() {
        let mut w = say(0.0, "Hari ini kita akan bahas cara");
        w.extend(say(4.0, "maaf ulang"));
        w.extend(say(6.0, "Hari ini kita akan bahas tiga cara menyeduh kopi."));
        w.extend(say(11.0, "Pertama siapkan air panas."));
        let cuts = tidy(retakes(&w));
        assert_eq!(cuts.len(), 1, "{cuts:?}");
        assert_eq!((cuts[0].start, cuts[0].end), (0.0, 6.0));
        assert!(cuts[0].sure);
    }

    #[test]
    fn three_takes_merge_into_one_cut() {
        let mut w = say(0.0, "Kopi ini berasal dari");
        w.extend(say(3.0, "Kopi ini berasal dari Gayo"));
        w.extend(say(7.0, "Kopi ini berasal dari Gayo di Aceh."));
        let cuts = tidy(retakes(&w));
        assert_eq!(cuts.len(), 1, "{cuts:?}");
        assert_eq!((cuts[0].start, cuts[0].end), (0.0, 7.0));
    }

    #[test]
    fn parallel_sentences_are_not_retakes() {
        let mut w = say(0.0, "Yang pertama kita siapkan airnya dulu.");
        w.extend(say(4.0, "Yang kedua giling bijinya sampai halus."));
        w.extend(say(8.0, "Yang ketiga tuang pelan-pelan ke gelas."));
        assert!(retakes(&w).is_empty());
    }

    fn timed(spec: &[(&str, f32, f32)]) -> Vec<TimedWord> {
        spec.iter().map(|&(text, first, last)| TimedWord { text: text.into(), first, last }).collect()
    }

    /// Waktu token dan batas bunyi dari rekaman uji: "Pertama, saya, saya siapkan air panas."
    #[test]
    fn words_start_where_their_sound_starts() {
        let act = Activity::new(&audio(19.0, &[(14.84, 15.39), (15.59, 16.1), (16.3, 17.03), (17.11, 18.17)]));
        let w = act.place_words(&timed(&[
            ("Pertama,", 14.92, 15.28),
            ("saya,", 16.0, 16.0),
            ("saya", 16.64, 16.64),
            ("siapkan", 16.92, 17.24),
            ("air", 17.56, 17.56),
            ("panas.", 17.86, 18.12),
        ]));
        assert!((w[2].start - 16.3).abs() < 0.04, "{w:?}");
        let cuts = detect(&act, &w, &Options::default());
        let on: Vec<&Cut> = cuts.iter().filter(|c| c.on && c.kind != CutKind::Silence).collect();
        assert_eq!(on.len(), 1, "{cuts:?}");
        assert!(on[0].kind == CutKind::Repeat && on[0].end <= 16.32, "{cuts:?}");
    }

    /// (kata, token pertama, token terakhir, mulai asli, selesai asli), diukur dengan kata yang direkam terpisah.
    #[test]
    fn placed_words_match_known_boundaries() {
        let known = [
            ("Hari,", 0.79, 0.79, 0.50, 0.94), ("ini,", 1.29, 1.29, 1.06, 1.42),
            ("kita,", 1.85, 1.85, 1.53, 1.95), ("akan,", 2.41, 2.41, 2.06, 2.52),
            ("bahas,", 2.83, 3.17, 2.63, 3.23), ("tiga,", 3.49, 3.63, 3.35, 3.72),
            ("cara,", 4.15, 4.15, 3.84, 4.26), ("menyeduh,", 4.55, 4.85, 4.38, 4.91),
            ("kopi.", 5.23, 5.39, 5.03, 5.45), ("Pertama,", 6.17, 6.49, 6.04, 6.59),
            ("saya,", 7.11, 7.11, 6.71, 7.25), ("siapkan,", 7.59, 7.99, 7.37, 8.06),
            ("air,", 8.51, 8.51, 8.19, 8.57), ("panas,", 8.89, 9.17, 8.69, 9.23),
            ("sekitar,", 9.61, 9.95, 9.36, 9.99), ("sembilan,", 10.51, 10.67, 10.12, 10.78),
            ("puluh,", 11.05, 11.25, 10.90, 11.30), ("derajat.", 11.59, 11.93, 11.43, 11.96),
            ("Lalu,", 12.69, 12.87, 12.55, 12.97), ("kita,", 13.39, 13.39, 13.09, 13.50),
            ("menunggu,", 13.81, 14.11, 13.62, 14.16), ("sebentar.", 14.51, 14.81, 14.28, 14.92),
        ];
        // Ucapan memudar di tepinya: di rekaman asli bunyi terdeteksi sekitar 10 ms lebih sempit.
        let act = Activity::new(&audio(16.02, &known.map(|k| (k.3 + 0.01, k.4 - 0.01))));
        let w = act.place_words(&timed(&known.map(|k| (k.0, k.1, k.2))));
        for (w, k) in w.iter().zip(&known) {
            assert!((w.start - k.3).abs() < 0.13 && (w.end - k.4).abs() < 0.13, "{w:?} {k:?}");
        }
        let cuts = detect(&act, &w, &Options::default());
        assert!(cuts.iter().all(|c| c.kind == CutKind::Silence), "{cuts:?}");
    }

    #[test]
    fn sound_attached_to_a_word_is_only_suggested() {
        let act = Activity::new(&audio(5.0, &[(0.5, 1.0), (2.0, 3.0)]));
        let cuts = loose_sounds(&act, &words("halo@2.5-3.0"));
        let on: Vec<bool> = cuts.iter().map(|c| c.on).collect();
        assert_eq!(on, [true, false], "{cuts:?}");
    }

    #[test]
    fn chunks_split_inside_pauses_and_cover_all_speech() {
        let act = Activity::new(&audio(60.0, &[(1.0, 20.0), (21.0, 40.0), (41.0, 59.0)]));
        let chunks = act.chunks(28.0);
        assert!(chunks.iter().all(|(a, b)| b - a <= 28.0));
        assert!((chunks[0].1 - 20.5).abs() < 0.1, "{chunks:?}");
        assert!(chunks[0].0 < 1.0 && chunks.last().unwrap().1 >= 59.0);
        assert!(chunks.windows(2).all(|p| p[0].1 == p[1].0));
        assert!(Activity::new(&[]).chunks(28.0).is_empty());
    }
}
