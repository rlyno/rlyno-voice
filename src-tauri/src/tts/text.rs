//! Persiapan naskah: memecah jadi bagian yang aman untuk model, dan menetralkan tanda kurung.

/// Batas huruf per bagian. Model bisa melantur pada satu potongan yang terlalu panjang.
pub const MAX_PART_CHARS: usize = 400;
/// Batas panjang deskripsi suara.
pub const MAX_DESCRIPTION_CHARS: usize = 500;

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Gabungkan potongan berurutan (dipisah spasi) sampai mendekati batas.
fn pack<'a>(pieces: impl Iterator<Item = &'a str>, limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for piece in pieces {
        if !current.is_empty() && char_len(&current) + char_len(piece) + 1 > limit {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(piece);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn split_sentences(paragraph: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev_end = false;
    for (i, c) in paragraph.char_indices() {
        if prev_end && c.is_whitespace() {
            out.push(paragraph[start..i].trim());
            start = i;
        }
        prev_end = matches!(c, '.' | '!' | '?' | '…') || (prev_end && matches!(c, '"' | '”' | ')' | '\''));
    }
    out.push(paragraph[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// Satu paragraf (baris) menjadi satu bagian; paragraf panjang dipecah per kalimat, lalu per kata.
pub fn split_script(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for line in text.lines() {
        let paragraph = line.split_whitespace().collect::<Vec<_>>().join(" ");
        // Baris tanpa huruf atau angka (mis. "---") tidak punya apa pun untuk dibacakan.
        if !paragraph.chars().any(char::is_alphanumeric) {
            continue;
        }
        if char_len(&paragraph) <= MAX_PART_CHARS {
            parts.push(paragraph);
            continue;
        }
        let mut pieces: Vec<String> = Vec::new();
        for sentence in split_sentences(&paragraph) {
            if char_len(sentence) <= MAX_PART_CHARS {
                pieces.push(sentence.to_string());
            } else {
                pieces.extend(pack(sentence.split(' '), MAX_PART_CHARS));
            }
        }
        parts.extend(pack(pieces.iter().map(String::as_str), MAX_PART_CHARS));
    }
    parts
}

/// Model membaca "(…)" di awal teks sebagai perintah gaya, bukan ucapan. Kurung dijadikan jeda koma
/// supaya isi naskah selalu dibacakan.
pub fn sanitize_input(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '(' | '（' | '[' => {
                if !out.trim_end().is_empty() && !out.trim_end().ends_with([',', '.', '!', '?', ':', ';']) {
                    out.truncate(out.trim_end().len());
                    out.push_str(", ");
                }
            }
            ')' | '）' | ']' => {}
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Deskripsi suara dikirim di dalam kurung, jadi kurung di dalamnya dibuang.
pub fn sanitize_description(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if matches!(c, '(' | ')' | '（' | '）') || c.is_whitespace() { ' ' } else { c })
        .collect();
    let joined = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(MAX_DESCRIPTION_CHARS).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_become_parts_and_blank_lines_vanish() {
        assert_eq!(split_script("Satu.  Dua.\n\n---\n  Tiga.\r\n"), ["Satu. Dua.", "Tiga."]);
        assert!(split_script(" \n\n").is_empty());
    }

    #[test]
    fn long_paragraph_splits_at_sentences() {
        let sentence = format!("{}.", "kata ".repeat(50).trim());
        let parts = split_script(&[sentence.as_str(); 4].join(" "));
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|p| p.chars().count() <= MAX_PART_CHARS && p.ends_with('.')));
    }

    #[test]
    fn long_text_without_punctuation_loses_no_words() {
        let text = (0..400).map(|i| format!("é{i}")).collect::<Vec<_>>().join(" ");
        let parts = split_script(&text);
        assert!(parts.iter().all(|p| p.chars().count() <= MAX_PART_CHARS));
        assert_eq!(parts.join(" "), text);
    }

    #[test]
    fn leading_parenthesis_is_spoken_not_a_style() {
        assert_eq!(sanitize_input("(Bisik) halo"), "Bisik halo");
        assert_eq!(sanitize_input("Harga naik (dua kali) lagi"), "Harga naik, dua kali lagi");
    }

    #[test]
    fn description_has_no_parentheses_and_is_bounded() {
        assert_eq!(sanitize_description(" pria (muda)\n hangat "), "pria muda hangat");
        assert_eq!(sanitize_description(&"a".repeat(900)).len(), MAX_DESCRIPTION_CHARS);
    }
}
