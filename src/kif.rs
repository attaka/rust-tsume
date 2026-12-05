//! Minimal KIF (Kakinoki format) reader for the composed line (作意) of
//! a tsume problem: extracts the main-line moves and converts them to
//! `Move`s. Only the subset used by the Kanju database KIF files is
//! supported: full-width destination coordinates or 同 (same square as
//! the previous move), piece names, 成 / 不成 / 打 suffixes, and the
//! `(from-file from-rank)` origin marker on board moves.

use crate::board::Move;

fn fw_digit(c: char) -> Option<u8> {
    match c {
        '１' => Some(1),
        '２' => Some(2),
        '３' => Some(3),
        '４' => Some(4),
        '５' => Some(5),
        '６' => Some(6),
        '７' => Some(7),
        '８' => Some(8),
        '９' => Some(9),
        _ => None,
    }
}

fn kanji_rank(c: char) -> Option<u8> {
    match c {
        '一' => Some(1),
        '二' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn drop_letter(piece: char) -> Option<char> {
    match piece {
        '歩' => Some('P'),
        '香' => Some('L'),
        '桂' => Some('N'),
        '銀' => Some('S'),
        '金' => Some('G'),
        '角' => Some('B'),
        '飛' => Some('R'),
        _ => None,
    }
}

fn rank_letter(rank: u8) -> char {
    (b'a' + rank - 1) as char
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '　'
}

/// Extract the composed line from KIF text as a list of moves.
pub fn sakui_line_from_kif(text: &str) -> Result<Vec<Move>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut moves: Vec<Move> = Vec::new();
    let mut prev_to: Option<(u8, u8)> = None; // (file, rank 1-9)
    for raw in text.lines() {
        let t = raw.trim();
        let bytes = t.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == 0 || i >= bytes.len() {
            continue;
        }
        let rest = t[i..].trim_start_matches([' ', '　']);
        if rest.starts_with('詰') {
            break; // "N 詰み" terminates the line
        }
        let chars: Vec<char> = rest.chars().collect();
        let mut pos = 0usize;
        let skip_spaces = |chars: &Vec<char>, mut p: usize| {
            while p < chars.len() && is_space(chars[p]) {
                p += 1;
            }
            p
        };
        // Destination: 同 or full-width file + kanji rank.
        if pos >= chars.len() {
            continue;
        }
        let (dfile, drank) = if chars[pos] == '同' {
            pos += 1;
            prev_to.ok_or("同 with no previous move")?
        } else {
            let f = fw_digit(chars[pos]).ok_or_else(|| format!("bad file in {rest}"))?;
            let r = chars
                .get(pos + 1)
                .and_then(|&c| kanji_rank(c))
                .ok_or_else(|| format!("bad rank in {rest}"))?;
            pos += 2;
            (f, r)
        };
        pos = skip_spaces(&chars, pos);
        // Piece name (two-char promoted names first).
        let tail: String = chars[pos..].iter().collect();
        let (piece_len, first_piece_char) =
            if tail.starts_with("成香") || tail.starts_with("成桂") || tail.starts_with("成銀")
            {
                (2usize, '成')
            } else {
                (1usize, tail.chars().next().ok_or("missing piece")?)
            };
        pos += piece_len;
        // Suffixes and origin: scan the remaining text of this move.
        let after: String = chars[pos..].iter().collect();
        let is_drop = after.contains('打');
        let promote = after.starts_with('成');
        let usi = if is_drop {
            let letter =
                drop_letter(first_piece_char).ok_or_else(|| "bad drop piece".to_string())?;
            format!("{}*{}{}", letter, dfile, rank_letter(drank))
        } else {
            let open = after
                .find('(')
                .ok_or_else(|| format!("no origin in {rest}"))?;
            let after_open = &after[open + 1..];
            let close_rel = after_open.find(')').ok_or("unclosed origin")?;
            let inner = &after_open[..close_rel];
            let mut it = inner.chars();
            let ff: u8 = it
                .next()
                .and_then(|c| c.to_digit(10))
                .filter(|&d| (1..=9).contains(&d))
                .ok_or("bad from file")? as u8;
            let fr: u8 = it
                .next()
                .and_then(|c| c.to_digit(10))
                .filter(|&d| (1..=9).contains(&d))
                .ok_or("bad from rank")? as u8;
            if it.next().is_some() {
                return Err(format!("bad origin in {rest}"));
            }
            format!(
                "{}{}{}{}{}",
                ff,
                rank_letter(fr),
                dfile,
                rank_letter(drank),
                if promote { "+" } else { "" }
            )
        };
        let mv = Move::from_usi(&usi).ok_or_else(|| format!("bad USI {usi}"))?;
        moves.push(mv);
        prev_to = Some((dfile, drank));
    }
    if moves.is_empty() {
        return Err("no moves found".into());
    }
    Ok(moves)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_paren_before_open_paren_returns_err_instead_of_panicking() {
        let err = sakui_line_from_kif("1 ２三金)(32").unwrap_err();
        assert!(err.contains("unclosed origin"), "unexpected err: {err}");
    }

    #[test]
    fn extra_or_zero_digits_in_origin_are_rejected() {
        assert!(sakui_line_from_kif("1 ２三金(03)").is_err());
        assert!(sakui_line_from_kif("1 ２三金(321)").is_err());
        assert!(sakui_line_from_kif("1 ２三金(076)").is_err());
        assert!(sakui_line_from_kif("1 ２三金(706)").is_err());
        assert!(sakui_line_from_kif("1 ２三金(7a6)").is_err());
        assert!(sakui_line_from_kif("1 ２三金()").is_err());
    }

    #[test]
    fn drop_move_with_elapsed_time_parens_is_accepted() {
        let moves = sakui_line_from_kif("1 ２三金打 ( 0:01/00:00:01)\n2 詰み\n").unwrap();
        assert_eq!(moves, vec![Move::from_usi("G*2c").unwrap()]);
    }

    #[test]
    fn utf8_bom_prefix_is_accepted() {
        let moves = sakui_line_from_kif("\u{feff}1 ２三金(32)\n2 詰み\n").unwrap();
        assert_eq!(moves, vec![Move::from_usi("3b2c").unwrap()]);
    }
}
