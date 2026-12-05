//! Rules for suggesting tag changes. Suggestions for empty fields are
//! pre-selected; changing a field that already has a value needs an explicit
//! choice; a filled field is never replaced by an empty one; nothing is ever
//! accepted automatically.

use serde::{Deserialize, Serialize};

use crate::tags::TagSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Track,
    TrackTotal,
    Disc,
    DiscTotal,
    Year,
    Genre,
    Compilation,
}

/// Fields shared by the whole album (shown once on the review screen).
pub const ALBUM_FIELDS: [Field; 7] = [
    Field::Album,
    Field::AlbumArtist,
    Field::Year,
    Field::Genre,
    Field::DiscTotal,
    Field::TrackTotal,
    Field::Compilation,
];
/// Fields that differ per song.
pub const TRACK_FIELDS: [Field; 4] = [Field::Track, Field::Title, Field::Artist, Field::Disc];

fn num(v: Option<u32>) -> Option<String> {
    v.map(|n| n.to_string())
}

impl Field {
    pub fn get(self, t: &TagSet) -> Option<String> {
        match self {
            Field::Title => t.title.clone(),
            Field::Artist => t.artist.clone(),
            Field::Album => t.album.clone(),
            Field::AlbumArtist => t.album_artist.clone(),
            Field::Track => num(t.track),
            Field::TrackTotal => num(t.track_total),
            Field::Disc => num(t.disc),
            Field::DiscTotal => num(t.disc_total),
            Field::Year => num(t.year),
            Field::Genre => t.genre.clone(),
            Field::Compilation => t.compilation.then(|| "1".to_owned()),
        }
        .filter(|s| !s.trim().is_empty())
    }

    /// Sets a value from text; invalid numbers are ignored (`false`).
    pub fn set(self, t: &mut TagSet, value: Option<&str>) -> bool {
        let text = value.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let number = |s: &Option<String>| -> Result<Option<u32>, ()> {
            match s {
                None => Ok(None),
                Some(s) => s.parse::<u32>().ok().filter(|&n| n > 0).map(Some).ok_or(()),
            }
        };
        match self {
            Field::Title => t.title = text,
            Field::Artist => t.artist = text,
            Field::Album => t.album = text,
            Field::AlbumArtist => t.album_artist = text,
            Field::Genre => t.genre = text,
            Field::Compilation => t.compilation = text.is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true")),
            Field::Year => match number(&text) {
                Ok(y) if y.is_none_or(|y| (1000..=2999).contains(&y)) => t.year = y,
                _ => return false,
            },
            Field::Track | Field::TrackTotal | Field::Disc | Field::DiscTotal => {
                let Ok(n) = number(&text) else { return false };
                match self {
                    Field::Track => t.track = n,
                    Field::TrackTotal => t.track_total = n,
                    Field::Disc => t.disc = n,
                    _ => t.disc_total = n,
                }
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRow {
    pub field: Field,
    pub current: Option<String>,
    pub proposed: Option<String>,
    /// Ticked when the screen opens: only when the current value is empty.
    pub preselected: bool,
}

/// Rows where the suggestion adds or changes something. A suggestion that
/// would empty a field is never offered.
pub fn rows(current: &TagSet, suggested: &TagSet, fields: &[Field]) -> Vec<FieldRow> {
    fields
        .iter()
        .filter_map(|&f| {
            let (cur, prop) = (f.get(current), f.get(suggested));
            let prop = prop?;
            if cur.as_deref().is_some_and(|c| c == prop) {
                return None;
            }
            Some(FieldRow { field: f, preselected: cur.is_none(), current: cur, proposed: Some(prop) })
        })
        .collect()
}

/// Whether the review screen should come up before converting: only when a
/// suggestion would fill something that is empty now.
pub fn needs_review(rows: &[FieldRow]) -> bool {
    rows.iter().any(|r| r.preselected)
}

/// The values to write, given what the user ended up with on the screen.
/// Whatever happens, a field that had a value never ends up empty.
pub fn finalize(current: &TagSet, chosen: &TagSet) -> TagSet {
    let mut out = chosen.clone();
    for f in ALBUM_FIELDS.iter().chain(TRACK_FIELDS.iter()) {
        if *f == Field::Compilation {
            continue;
        }
        if f.get(&out).is_none()
            && let Some(cur) = f.get(current)
        {
            f.set(&mut out, Some(&cur));
        }
    }
    out
}

/// "Accept all missing": take every pre-selected suggestion, nothing else.
pub fn accept_missing(current: &TagSet, suggested: &TagSet) -> TagSet {
    let mut out = current.clone();
    for r in rows(current, suggested, &[ALBUM_FIELDS.as_slice(), TRACK_FIELDS.as_slice()].concat()) {
        if r.preselected {
            r.field.set(&mut out, r.proposed.as_deref());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur() -> TagSet {
        TagSet {
            title: Some("So what".into()),
            artist: Some("Miles Davis".into()),
            track: Some(1),
            ..Default::default()
        }
    }
    fn sug() -> TagSet {
        TagSet {
            title: Some("So What".into()),
            artist: Some("Miles Davis".into()),
            album: Some("Kind of Blue".into()),
            album_artist: Some("Miles Davis".into()),
            track: Some(1),
            track_total: Some(5),
            year: Some(1959),
            genre: Some("Jazz".into()),
            ..Default::default()
        }
    }

    #[test]
    fn only_empty_fields_are_preselected() {
        let all = [ALBUM_FIELDS.as_slice(), TRACK_FIELDS.as_slice()].concat();
        let r = rows(&cur(), &sug(), &all);
        let title = r.iter().find(|r| r.field == Field::Title).unwrap();
        assert!(!title.preselected, "changing an existing title needs an explicit choice");
        assert_eq!(title.current.as_deref(), Some("So what"));
        for f in [Field::Album, Field::AlbumArtist, Field::Year, Field::Genre, Field::TrackTotal] {
            assert!(r.iter().find(|r| r.field == f).unwrap().preselected, "{f:?}");
        }
        // Same values are not offered at all.
        assert!(!r.iter().any(|r| r.field == Field::Artist || r.field == Field::Track));
        assert!(needs_review(&r));
    }

    #[test]
    fn empty_suggestions_are_never_offered() {
        let r = rows(&sug(), &TagSet::default(), &ALBUM_FIELDS);
        assert!(r.is_empty());
        assert!(!needs_review(&r));
    }

    #[test]
    fn only_changes_to_filled_fields_do_not_force_the_review() {
        let mut s = cur();
        s.title = Some("So What".into());
        assert!(!needs_review(&rows(&cur(), &s, &TRACK_FIELDS)));
    }

    #[test]
    fn accept_missing_fills_gaps_and_keeps_existing_values() {
        let out = accept_missing(&cur(), &sug());
        assert_eq!(out.title.as_deref(), Some("So what"), "existing title kept");
        assert_eq!(out.album.as_deref(), Some("Kind of Blue"));
        assert_eq!(out.year, Some(1959));
        assert_eq!(out.track_total, Some(5));
    }

    #[test]
    fn finalize_never_empties_a_filled_field() {
        let mut chosen = cur();
        chosen.title = None;
        chosen.artist = Some("  ".into());
        chosen.track = None;
        let out = finalize(&cur(), &chosen);
        assert_eq!(out.title.as_deref(), Some("So what"));
        assert_eq!(out.artist.as_deref(), Some("Miles Davis"));
        assert_eq!(out.track, Some(1));
    }

    #[test]
    fn hand_edits_are_validated() {
        let mut t = TagSet::default();
        assert!(Field::Year.set(&mut t, Some("1959")));
        assert!(!Field::Year.set(&mut t, Some("59x")));
        assert!(!Field::Year.set(&mut t, Some("123")));
        assert_eq!(t.year, Some(1959));
        assert!(!Field::Track.set(&mut t, Some("0")));
        assert!(Field::Track.set(&mut t, Some(" 7 ")));
        assert_eq!(t.track, Some(7));
        assert!(Field::Title.set(&mut t, Some("  Blue in Green ")));
        assert_eq!(t.title.as_deref(), Some("Blue in Green"));
    }
}
