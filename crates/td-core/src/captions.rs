//! Every uploaded message describes itself, so a drive can be rebuilt from Telegram alone.

use crate::crypto::DriveKey;

/// Telegram allows 1024 UTF-16 units in a caption.
const MAX_UNITS: usize = 1000;
const PREFIX: &str = "td|v2|";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PartCaption {
    pub path: String,
    /// 1-based part number.
    pub part: u32,
    pub parts: u32,
    pub size: u64,
    pub total: u64,
    pub mtime: i64,
    pub encrypted: bool,
    /// Groups the parts of one upload and finds a message again after a lost reply.
    pub upload_id: String,
    pub sum: Option<String>,
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

impl PartCaption {
    /// `|` cannot occur in Windows file names, which makes it a safe separator.
    fn body(&self, path: &str) -> String {
        format!(
            "part={}/{}|size={}|total={}|mtime={}|{}path={path}",
            self.part,
            self.parts,
            self.size,
            self.total,
            self.mtime,
            self.sum.as_ref().map(|s| format!("sum={s}|")).unwrap_or_default()
        )
    }

    pub fn encode(&self, key: Option<&DriveKey>) -> String {
        let head = format!("{PREFIX}id={}|enc={}|", self.upload_id, key.is_some() as u8);
        // Over-long paths lose leading folders, never the file name.
        let mut path = self.path.clone();
        loop {
            let body = self.body(&path);
            let text = match key {
                Some(k) => format!("{head}m={}", k.seal_text(&body)),
                None => format!("{head}{body}"),
            };
            if units(&text) <= MAX_UNITS {
                return text;
            }
            match path[1..].find('/') {
                Some(i) => path = path[i + 1..].to_string(),
                None => return head,
            }
        }
    }

    /// Reads v2 captions and the v1 captions of earlier builds.
    pub fn parse(text: &str, key: Option<&DriveKey>) -> Option<Self> {
        let rest = text.strip_prefix(PREFIX).or_else(|| text.strip_prefix("td|v1|"))?;
        let mut out = Self::default();
        out.read_fields(rest);
        if let Some(sealed) = rest.split('|').find_map(|f| f.strip_prefix("m=")) {
            out.read_fields(&key?.open_text(sealed)?);
        }
        (out.part >= 1 && out.parts >= out.part && !out.path.is_empty()).then_some(out)
    }

    fn read_fields(&mut self, s: &str) {
        for f in s.split('|') {
            let Some((k, v)) = f.split_once('=') else { continue };
            match k {
                "path" => self.path = v.to_string(),
                "part" => {
                    if let Some((a, b)) = v.split_once('/') {
                        self.part = a.parse().unwrap_or(0);
                        self.parts = b.parse().unwrap_or(0);
                    }
                }
                "size" => self.size = v.parse().unwrap_or(0),
                "total" => self.total = v.parse().unwrap_or(0),
                "mtime" => self.mtime = v.parse().unwrap_or(0),
                "enc" => self.encrypted = v == "1",
                "sum" => self.sum = Some(v.to_string()),
                "id" => self.upload_id = v.to_string(),
                _ => {}
            }
        }
    }
}

/// For a message that belongs to no drive but must be found again after a lost reply.
pub fn with_upload_id(upload_id: &str, text: &str) -> String {
    format!("{PREFIX}id={upload_id}|{text}")
}

/// True when `text` belongs to the given upload, whatever its encryption.
pub fn has_upload_id(text: &str, upload_id: &str) -> bool {
    text.starts_with(PREFIX) && text.split('|').any(|f| f.strip_prefix("id=") == Some(upload_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(path: &str) -> PartCaption {
        PartCaption {
            path: path.into(),
            part: 2,
            parts: 3,
            size: 10,
            total: 25,
            mtime: 99,
            encrypted: false,
            upload_id: "abc-2".into(),
            sum: Some("0123".into()),
        }
    }

    #[test]
    fn round_trips_plain_and_sealed() {
        let c = sample("/Docs/a=b.txt");
        assert_eq!(PartCaption::parse(&c.encode(None), None).unwrap(), c);
        let key = DriveKey::from_bytes(&[3; 32]).unwrap();
        let text = c.encode(Some(&key));
        assert!(!text.contains("Docs") && has_upload_id(&text, "abc-2"));
        let back = PartCaption::parse(&text, Some(&key)).unwrap();
        assert!(back.encrypted && back.path == c.path);
        assert!(PartCaption::parse(&text, None).is_none());
    }

    #[test]
    fn long_paths_stay_within_the_telegram_limit() {
        let long = format!("/{}/{}/file.bin", "ä".repeat(240), "文".repeat(240)).repeat(3);
        let key = DriveKey::from_bytes(&[3; 32]).unwrap();
        for k in [None, Some(&key)] {
            let t = sample(&long).encode(k);
            assert!(units(&t) <= 1024);
            assert!(PartCaption::parse(&t, k).unwrap().path.ends_with("/file.bin"));
        }
    }

    #[test]
    fn reads_captions_of_earlier_builds() {
        let c = PartCaption::parse(
            "td|v1|path=/New folder/a.pdf|part=1/1|size=45|total=45|enc=0|sha256=aa",
            None,
        )
        .unwrap();
        assert_eq!((c.path.as_str(), c.part, c.total), ("/New folder/a.pdf", 1, 45));
        assert!(PartCaption::parse("holiday photo", None).is_none());
    }
}
