//! Clean-room pure-Rust implementation of Lawrence Philips' Double Metaphone algorithm.
//!
//! Produces 4-character primary and secondary phonetic codes. Operates exclusively on `char`
//! indices so arbitrary UTF-8 input (including accented letters, CJK, and emoji) is safe.

const MAX_CODE_LEN: usize = 4;

/// Computes the 4-character `(primary, secondary)` Double Metaphone codes for `input`.
#[allow(clippy::if_same_then_else)]
pub fn double_metaphone(input: &str) -> (String, String) {
    let mut chars: Vec<char> = Vec::new();
    for ch in input.trim().chars() {
        for uc in ch.to_uppercase() {
            chars.push(normalize_char(uc));
        }
    }
    if chars.is_empty() {
        return (String::new(), String::new());
    }
    let len = chars.len();
    let slavo_germanic = is_slavo_germanic(&chars);

    let mut primary = String::with_capacity(MAX_CODE_LEN);
    let mut secondary = String::with_capacity(MAX_CODE_LEN);
    let mut current: isize = 0;

    // Skip silent initial prefixes.
    if starts_with_any(&chars, 0, &["GN", "KN", "PN", "WR", "PS"]) {
        current += 1;
    }

    // Initial 'X' is pronounced 'Z' -> 'S'.
    if at(&chars, 0) == 'X' {
        push_both(&mut primary, &mut secondary, "S");
        current += 1;
    }

    while (current as usize) < len
        && (primary.len() < MAX_CODE_LEN || secondary.len() < MAX_CODE_LEN)
    {
        let ch = at(&chars, current);
        match ch {
            'A' | 'E' | 'I' | 'O' | 'U' | 'Y' => {
                if current == 0 {
                    push_both(&mut primary, &mut secondary, "A");
                }
                current += 1;
            }
            'B' => {
                push_both(&mut primary, &mut secondary, "P");
                current += if at(&chars, current + 1) == 'B' { 2 } else { 1 };
            }
            'C' => {
                // Germanic 'c' after non-vowel 'ach'
                if current > 1
                    && !is_vowel(at(&chars, current - 2))
                    && starts_with_any(&chars, current - 1, &["ACH"])
                    && at(&chars, current + 2) != 'I'
                    && (at(&chars, current + 2) != 'E'
                        || starts_with_any(&chars, current - 2, &["BACHER", "MACHER"]))
                {
                    push_both(&mut primary, &mut secondary, "K");
                    current += 2;
                } else if current == 0 && starts_with_any(&chars, current, &["CAESAR"]) {
                    push_both(&mut primary, &mut secondary, "S");
                    current += 2;
                } else if starts_with_any(&chars, current, &["CHIA"]) {
                    push_both(&mut primary, &mut secondary, "K");
                    current += 2;
                } else if starts_with_any(&chars, current, &["CH"]) {
                    if current > 0 && starts_with_any(&chars, current, &["CHAE"]) {
                        push_alt(&mut primary, &mut secondary, "K", "X");
                        current += 2;
                    } else if current == 0
                        && (starts_with_any(&chars, current + 1, &["HARAC", "HARIS"])
                            || starts_with_any(&chars, current + 1, &["HOR", "HYM", "HIA", "HEM"]))
                        && !starts_with_any(&chars, 0, &["CHORE"])
                    {
                        push_both(&mut primary, &mut secondary, "K");
                        current += 2;
                    } else if starts_with_any(&chars, 0, &["VAN ", "VON ", "SCH"])
                        || starts_with_any(&chars, current - 2, &["ORCHES", "ARCHIT", "ORCHID"])
                        || starts_with_any(&chars, current + 2, &["T", "S"])
                        || ((starts_with_any(&chars, current - 1, &["A", "O", "U", "E"])
                            || current == 0)
                            && (starts_with_any(
                                &chars,
                                current + 2,
                                &["L", "R", "N", "M", "B", "H", "F", "V", "W", " "],
                            ) || (current + 2) as usize == len))
                    {
                        push_both(&mut primary, &mut secondary, "K");
                        current += 2;
                    } else {
                        if current > 0 {
                            if starts_with_any(&chars, 0, &["MC"]) {
                                push_both(&mut primary, &mut secondary, "K");
                            } else {
                                push_alt(&mut primary, &mut secondary, "X", "K");
                            }
                        } else {
                            push_both(&mut primary, &mut secondary, "X");
                        }
                        current += 2;
                    }
                } else if starts_with_any(&chars, current, &["CZ"])
                    && !starts_with_any(&chars, current - 2, &["WICZ"])
                {
                    push_alt(&mut primary, &mut secondary, "S", "X");
                    current += 2;
                } else if starts_with_any(&chars, current + 1, &["CIA"]) {
                    push_both(&mut primary, &mut secondary, "X");
                    current += 3;
                } else if starts_with_any(&chars, current, &["CC"])
                    && !(current == 1 && at(&chars, 0) == 'M')
                {
                    if starts_with_any(&chars, current + 2, &["I", "E", "H"])
                        && !starts_with_any(&chars, current + 2, &["HU"])
                    {
                        if (current == 1 && at(&chars, current - 1) == 'A')
                            || starts_with_any(&chars, current - 1, &["UCCEE", "UCCES"])
                        {
                            push_both(&mut primary, &mut secondary, "KS");
                        } else {
                            push_both(&mut primary, &mut secondary, "X");
                        }
                        current += 3;
                    } else {
                        push_both(&mut primary, &mut secondary, "K");
                        current += 2;
                    }
                } else if starts_with_any(&chars, current, &["CK", "CG", "CQ"]) {
                    push_both(&mut primary, &mut secondary, "K");
                    current += 2;
                } else if starts_with_any(&chars, current, &["CI", "CE", "CY"]) {
                    if starts_with_any(&chars, current, &["CIO", "CIE", "CIA"]) {
                        push_alt(&mut primary, &mut secondary, "S", "X");
                    } else {
                        push_both(&mut primary, &mut secondary, "S");
                    }
                    current += 2;
                } else {
                    push_both(&mut primary, &mut secondary, "K");
                    if starts_with_any(&chars, current + 1, &[" C", " Q", " G"]) {
                        current += 3;
                    } else if starts_with_any(&chars, current + 1, &["C", "K", "Q"])
                        && !starts_with_any(&chars, current + 1, &["CE", "CI"])
                    {
                        current += 2;
                    } else {
                        current += 1;
                    }
                }
            }
            'D' => {
                if starts_with_any(&chars, current, &["DG"]) {
                    if starts_with_any(&chars, current + 2, &["I", "E", "Y"]) {
                        push_both(&mut primary, &mut secondary, "J");
                        current += 3;
                    } else {
                        push_both(&mut primary, &mut secondary, "TK");
                        current += 2;
                    }
                } else if starts_with_any(&chars, current, &["DT", "DD"]) {
                    push_both(&mut primary, &mut secondary, "T");
                    current += 2;
                } else {
                    push_both(&mut primary, &mut secondary, "T");
                    current += 1;
                }
            }
            'F' => {
                push_both(&mut primary, &mut secondary, "F");
                current += if at(&chars, current + 1) == 'F' { 2 } else { 1 };
            }
            'G' => {
                if at(&chars, current + 1) == 'H' {
                    if current > 0 && !is_vowel(at(&chars, current - 1)) {
                        push_both(&mut primary, &mut secondary, "K");
                        current += 2;
                    } else if current == 0 {
                        if at(&chars, current + 2) == 'I' {
                            push_both(&mut primary, &mut secondary, "J");
                        } else {
                            push_both(&mut primary, &mut secondary, "K");
                        }
                        current += 2;
                    } else if (current > 1
                        && starts_with_any(&chars, current - 2, &["B", "H", "D"]))
                        || (current > 2 && starts_with_any(&chars, current - 3, &["B", "H", "D"]))
                        || (current > 3 && starts_with_any(&chars, current - 4, &["B", "H"]))
                    {
                        current += 2;
                    } else {
                        if current > 2
                            && at(&chars, current - 1) == 'U'
                            && starts_with_any(&chars, current - 3, &["C", "G", "L", "R", "T"])
                        {
                            push_both(&mut primary, &mut secondary, "F");
                        } else if current > 0 && at(&chars, current - 1) != 'I' {
                            push_both(&mut primary, &mut secondary, "K");
                        }
                        current += 2;
                    }
                } else if at(&chars, current + 1) == 'N' {
                    if current == 1 && is_vowel(at(&chars, 0)) && !slavo_germanic {
                        push_alt(&mut primary, &mut secondary, "KN", "N");
                    } else if !starts_with_any(&chars, current + 2, &["EY"])
                        && at(&chars, current + 1) != 'Y'
                        && !slavo_germanic
                    {
                        push_alt(&mut primary, &mut secondary, "N", "KN");
                    } else {
                        push_both(&mut primary, &mut secondary, "KN");
                    }
                    current += 2;
                } else if starts_with_any(&chars, current + 1, &["LI"]) && !slavo_germanic {
                    push_alt(&mut primary, &mut secondary, "KL", "L");
                    current += 2;
                } else if current == 0
                    && (at(&chars, current + 1) == 'Y'
                        || starts_with_any(
                            &chars,
                            current + 1,
                            &[
                                "ES", "EP", "EB", "EL", "EY", "IB", "IL", "IN", "IE", "EI", "ER",
                            ],
                        ))
                {
                    push_alt(&mut primary, &mut secondary, "K", "J");
                    current += 2;
                } else if (starts_with_any(&chars, current + 1, &["ER"])
                    || at(&chars, current + 1) == 'Y')
                    && !starts_with_any(&chars, 0, &["DANGER", "RANGER", "MANGER"])
                    && !starts_with_any(&chars, current - 1, &["E", "I", "RGY", "OGY"])
                {
                    push_alt(&mut primary, &mut secondary, "K", "J");
                    current += 2;
                } else if starts_with_any(&chars, current + 1, &["E", "I", "Y"])
                    || starts_with_any(&chars, current - 1, &["AGGI", "OGGI"])
                {
                    if starts_with_any(&chars, 0, &["VAN ", "VON ", "SCH"])
                        || starts_with_any(&chars, current + 1, &["ET"])
                    {
                        push_both(&mut primary, &mut secondary, "K");
                    } else if starts_with_any(&chars, current + 1, &["IER"]) {
                        push_both(&mut primary, &mut secondary, "J");
                    } else {
                        push_alt(&mut primary, &mut secondary, "J", "K");
                    }
                    current += 2;
                } else {
                    push_both(&mut primary, &mut secondary, "K");
                    current += if at(&chars, current + 1) == 'G' { 2 } else { 1 };
                }
            }
            'H' => {
                if (current == 0 || is_vowel(at(&chars, current - 1)))
                    && is_vowel(at(&chars, current + 1))
                {
                    push_both(&mut primary, &mut secondary, "H");
                    current += 2;
                } else {
                    current += 1;
                }
            }
            'J' => {
                if starts_with_any(&chars, current, &["JOSE"])
                    || starts_with_any(&chars, 0, &["SAN "])
                {
                    if (current == 0 && at(&chars, current + 4) == ' ')
                        || starts_with_any(&chars, 0, &["SAN "])
                    {
                        push_both(&mut primary, &mut secondary, "H");
                    } else {
                        push_alt(&mut primary, &mut secondary, "J", "H");
                    }
                    current += 1;
                } else {
                    if current == 0 && !starts_with_any(&chars, current, &["JOSE"]) {
                        push_alt(&mut primary, &mut secondary, "J", "A");
                    } else if is_vowel(at(&chars, current - 1))
                        && !slavo_germanic
                        && (at(&chars, current + 1) == 'A' || at(&chars, current + 1) == 'O')
                    {
                        push_alt(&mut primary, &mut secondary, "J", "H");
                    } else if (current + 1) as usize == len {
                        push_alt(&mut primary, &mut secondary, "J", "");
                    } else if !starts_with_any(
                        &chars,
                        current + 1,
                        &["L", "T", "K", "S", "N", "M", "B", "Z"],
                    ) && !starts_with_any(&chars, current - 1, &["S", "K", "L"])
                    {
                        push_both(&mut primary, &mut secondary, "J");
                    }
                    current += if at(&chars, current + 1) == 'J' { 2 } else { 1 };
                }
            }
            'K' => {
                push_both(&mut primary, &mut secondary, "K");
                current += if at(&chars, current + 1) == 'K' { 2 } else { 1 };
            }
            'L' => {
                if at(&chars, current + 1) == 'L' {
                    if ((current as usize) == len.saturating_sub(3)
                        && starts_with_any(&chars, current - 1, &["ILLO", "ILLA", "ALLE"]))
                        || ((starts_with_any(&chars, len as isize - 2, &["AS", "OS"])
                            || starts_with_any(&chars, len as isize - 1, &["A", "O"]))
                            && starts_with_any(&chars, current - 1, &["ALLE"]))
                    {
                        push_alt(&mut primary, &mut secondary, "L", "");
                        current += 2;
                    } else {
                        push_both(&mut primary, &mut secondary, "L");
                        current += 2;
                    }
                } else {
                    push_both(&mut primary, &mut secondary, "L");
                    current += 1;
                }
            }
            'M' => {
                push_both(&mut primary, &mut secondary, "M");
                if (starts_with_any(&chars, current - 1, &["UMB"])
                    && ((current + 1) as usize == len.saturating_sub(1)
                        || starts_with_any(&chars, current + 2, &["ER"])))
                    || at(&chars, current + 1) == 'M'
                {
                    current += 2;
                } else {
                    current += 1;
                }
            }
            'N' => {
                push_both(&mut primary, &mut secondary, "N");
                current += if at(&chars, current + 1) == 'N' { 2 } else { 1 };
            }
            'P' => {
                if at(&chars, current + 1) == 'H' {
                    push_both(&mut primary, &mut secondary, "F");
                    current += 2;
                } else {
                    push_both(&mut primary, &mut secondary, "P");
                    current += if starts_with_any(&chars, current + 1, &["P", "B"]) {
                        2
                    } else {
                        1
                    };
                }
            }
            'Q' => {
                push_both(&mut primary, &mut secondary, "K");
                current += if at(&chars, current + 1) == 'Q' { 2 } else { 1 };
            }
            'R' => {
                if (current + 1) as usize == len
                    && !slavo_germanic
                    && starts_with_any(&chars, current - 2, &["IE"])
                    && !starts_with_any(&chars, current - 4, &["ME", "MA"])
                {
                    push_alt(&mut primary, &mut secondary, "", "R");
                } else {
                    push_both(&mut primary, &mut secondary, "R");
                }
                current += if at(&chars, current + 1) == 'R' { 2 } else { 1 };
            }
            'S' => {
                if starts_with_any(&chars, current - 1, &["ISL", "YSL"]) {
                    current += 1;
                } else if current == 0 && starts_with_any(&chars, current, &["SUGAR"]) {
                    push_alt(&mut primary, &mut secondary, "X", "S");
                    current += 1;
                } else if starts_with_any(&chars, current, &["SH"]) {
                    if starts_with_any(&chars, current + 1, &["HEIM", "HOEK", "HOLM", "HOLZ"]) {
                        push_both(&mut primary, &mut secondary, "S");
                    } else {
                        push_both(&mut primary, &mut secondary, "X");
                    }
                    current += 2;
                } else if starts_with_any(&chars, current, &["SIO", "SIA", "SIAN"]) {
                    if slavo_germanic {
                        push_both(&mut primary, &mut secondary, "S");
                    } else {
                        push_alt(&mut primary, &mut secondary, "S", "X");
                    }
                    current += 3;
                } else if (current == 0
                    && starts_with_any(&chars, current + 1, &["M", "N", "L", "W"]))
                    || at(&chars, current + 1) == 'Z'
                {
                    push_alt(&mut primary, &mut secondary, "S", "X");
                    current += if at(&chars, current + 1) == 'Z' { 2 } else { 1 };
                } else if starts_with_any(&chars, current, &["SC"]) {
                    if at(&chars, current + 2) == 'H' {
                        if starts_with_any(
                            &chars,
                            current + 3,
                            &["OO", "ER", "EN", "UY", "ED", "EM"],
                        ) {
                            if starts_with_any(&chars, current + 3, &["ER", "EN"]) {
                                push_alt(&mut primary, &mut secondary, "X", "SK");
                            } else {
                                push_both(&mut primary, &mut secondary, "SK");
                            }
                        } else if current == 0 && !is_vowel(at(&chars, 3)) && at(&chars, 3) != 'W' {
                            push_alt(&mut primary, &mut secondary, "X", "S");
                        } else {
                            push_both(&mut primary, &mut secondary, "X");
                        }
                    } else if starts_with_any(&chars, current + 2, &["I", "E", "Y"]) {
                        push_both(&mut primary, &mut secondary, "S");
                    } else {
                        push_both(&mut primary, &mut secondary, "SK");
                    }
                    current += 3;
                } else {
                    if (current + 1) as usize == len
                        && starts_with_any(&chars, current - 2, &["AI", "OI"])
                    {
                        push_alt(&mut primary, &mut secondary, "", "S");
                    } else {
                        push_both(&mut primary, &mut secondary, "S");
                    }
                    current += if starts_with_any(&chars, current + 1, &["S", "Z"]) {
                        2
                    } else {
                        1
                    };
                }
            }
            'T' => {
                if starts_with_any(&chars, current, &["TION", "TIA", "TCH"]) {
                    push_both(&mut primary, &mut secondary, "X");
                    current += 3;
                } else if starts_with_any(&chars, current, &["TH", "TTH"]) {
                    if starts_with_any(&chars, current + 2, &["OM", "AM"])
                        || starts_with_any(&chars, 0, &["VAN ", "VON ", "SCH"])
                    {
                        push_both(&mut primary, &mut secondary, "T");
                    } else {
                        push_alt(&mut primary, &mut secondary, "0", "T");
                    }
                    current += 2;
                } else {
                    push_both(&mut primary, &mut secondary, "T");
                    current += if starts_with_any(&chars, current + 1, &["T", "D"]) {
                        2
                    } else {
                        1
                    };
                }
            }
            'V' => {
                push_both(&mut primary, &mut secondary, "F");
                current += if at(&chars, current + 1) == 'V' { 2 } else { 1 };
            }
            'W' => {
                if starts_with_any(&chars, current, &["WR"]) {
                    push_both(&mut primary, &mut secondary, "R");
                    current += 2;
                } else if current == 0
                    && (is_vowel(at(&chars, current + 1))
                        || starts_with_any(&chars, current, &["WH"]))
                {
                    if is_vowel(at(&chars, current + 1)) {
                        push_alt(&mut primary, &mut secondary, "A", "F");
                    } else {
                        push_both(&mut primary, &mut secondary, "A");
                    }
                    current += 1;
                } else if ((current + 1) as usize == len && is_vowel(at(&chars, current - 1)))
                    || starts_with_any(&chars, current - 1, &["EWSKI", "EWSKY", "OWSKI", "OWSKY"])
                    || starts_with_any(&chars, 0, &["SCH"])
                {
                    push_alt(&mut primary, &mut secondary, "", "F");
                    current += 1;
                } else if starts_with_any(&chars, current, &["WICZ", "WITZ"]) {
                    push_alt(&mut primary, &mut secondary, "TS", "FX");
                    current += 4;
                } else {
                    current += 1;
                }
            }
            'X' => {
                if !((current + 1) as usize == len
                    && (starts_with_any(&chars, current - 3, &["IAU", "EAU"])
                        || starts_with_any(&chars, current - 2, &["AU", "OU"])))
                {
                    push_both(&mut primary, &mut secondary, "KS");
                }
                current += if starts_with_any(&chars, current + 1, &["C", "X"]) {
                    2
                } else {
                    1
                };
            }
            'Z' => {
                if at(&chars, current + 1) == 'H' {
                    push_both(&mut primary, &mut secondary, "J");
                    current += 2;
                } else if starts_with_any(&chars, current + 1, &["ZO", "ZI", "ZA"])
                    || (slavo_germanic && current > 0 && at(&chars, current - 1) != 'T')
                {
                    push_alt(&mut primary, &mut secondary, "S", "TS");
                    current += if at(&chars, current + 1) == 'Z' { 2 } else { 1 };
                } else {
                    push_both(&mut primary, &mut secondary, "S");
                    current += if at(&chars, current + 1) == 'Z' { 2 } else { 1 };
                }
            }
            _ => {
                current += 1;
            }
        }
    }

    primary.truncate(MAX_CODE_LEN);
    secondary.truncate(MAX_CODE_LEN);
    (primary, secondary)
}

fn normalize_char(ch: char) -> char {
    match ch {
        'Ç' => 'S',
        'Ñ' => 'N',
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'Ý' | 'Ÿ' => 'Y',
        other => other,
    }
}

fn at(chars: &[char], idx: isize) -> char {
    if idx < 0 {
        '\0'
    } else {
        chars.get(idx as usize).copied().unwrap_or('\0')
    }
}

fn is_vowel(ch: char) -> bool {
    matches!(ch, 'A' | 'E' | 'I' | 'O' | 'U' | 'Y')
}

fn is_slavo_germanic(chars: &[char]) -> bool {
    for i in 0..chars.len() as isize {
        if matches!(at(chars, i), 'W' | 'K') || starts_with_any(chars, i, &["CZ", "WITZ"]) {
            return true;
        }
    }
    false
}

fn starts_with_any(chars: &[char], idx: isize, patterns: &[&str]) -> bool {
    if idx < 0 {
        return false;
    }
    let start = idx as usize;
    'outer: for pat in patterns {
        let mut offset = 0;
        for pc in pat.chars() {
            if chars.get(start + offset).copied() != Some(pc) {
                continue 'outer;
            }
            offset += 1;
        }
        return true;
    }
    false
}

fn push_both(primary: &mut String, secondary: &mut String, s: &str) {
    push_capped(primary, s);
    push_capped(secondary, s);
}

fn push_alt(primary: &mut String, secondary: &mut String, p: &str, s: &str) {
    push_capped(primary, p);
    push_capped(secondary, s);
}

fn push_capped(buf: &mut String, s: &str) {
    if buf.len() >= MAX_CODE_LEN {
        return;
    }
    let rem = MAX_CODE_LEN - buf.len();
    buf.push_str(&s[..s.len().min(rem)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_name_pairs_match_phonetically() {
        assert_eq!(double_metaphone("Steven"), double_metaphone("Stephen"));
        assert_eq!(double_metaphone("Sarah"), double_metaphone("Sara"));
        assert_eq!(double_metaphone("Catherine"), double_metaphone("Katherine"));
        assert_eq!(double_metaphone("Philip"), double_metaphone("Filip"));
        assert_eq!(double_metaphone("Bryan"), double_metaphone("Brian"));
        assert_eq!(double_metaphone("Marc"), double_metaphone("Mark"));
        assert_eq!(double_metaphone("Jon"), double_metaphone("John"));
        assert_eq!(double_metaphone("Eric"), double_metaphone("Erik"));
        assert_eq!(double_metaphone("Claire"), double_metaphone("Clare"));
        assert_eq!(double_metaphone("Caleb"), double_metaphone("Kaleb"));
        let (sp, ss) = double_metaphone("Smith");
        let (cp, cs) = double_metaphone("Schmidt");
        assert!(sp == cp || sp == cs || ss == cp || ss == cs);
    }

    #[test]
    fn non_ascii_and_empty_inputs_never_panic() {
        assert_eq!(double_metaphone(""), (String::new(), String::new()));
        assert_eq!(double_metaphone("   "), (String::new(), String::new()));
        assert_eq!(double_metaphone("田中"), (String::new(), String::new()));
        assert_eq!(double_metaphone("José"), double_metaphone("Jose"));
        assert_eq!(double_metaphone("🎯"), (String::new(), String::new()));
    }
}
