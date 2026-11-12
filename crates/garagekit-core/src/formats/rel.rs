//! Audio metadata `.rel` files (`*_game.dat151.rel`, `*_sounds.dat54.rel`, `*_amp.dat10.rel`).
//!
//! Layout from CodeWalker's `RelFile.cs`: type, data block, container name table, an index of
//! (name hash, offset, length) items, then two tables of file offsets pointing at hash fields in
//! the data block (references to other objects, and wave container hashes).
//!
//! FiveM gives every audio data file one slot ("chunk") in its type's metadata manager, and slot
//! numbers are 8 bits wide, so a server can only load about 256 files of each type, base game
//! included (citizenfx/fivem#2515, PR #4264). [`merge`] joins several files of one type into one,
//! so a pack of many engine sounds uses one slot per type instead of one per sound.

use super::FormatError;

type Result<T> = std::result::Result<T, FormatError>;

/// Data file types whose items are self-contained and referenced by hash only, so they can be merged.
pub const MERGEABLE: [u32; 3] = [151, 54, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelItem {
    pub hash: u32,
    /// Offset into the data block.
    pub offset: u32,
    pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelFile {
    pub kind: u32,
    /// Starts with a 4-byte header value, then the items.
    pub data: Vec<u8>,
    pub names: Vec<String>,
    pub items: Vec<RelItem>,
    /// File offsets (data block starts at 8) of hash fields that reference other objects.
    pub hash_offsets: Vec<u32>,
    /// File offsets of wave container hash fields.
    pub pack_offsets: Vec<u32>,
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u32(&mut self) -> Result<u32> {
        let v = self
            .b
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| FormatError::new("the audio file ends early"))?;
        self.pos += 4;
        Ok(u32::from_le_bytes(v.try_into().unwrap()))
    }
    fn count(&mut self, each: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        if n.saturating_mul(each) > self.b.len().saturating_sub(self.pos) {
            return Err(FormatError::new("the audio file has an impossible table size"));
        }
        Ok(n)
    }
}

/// The game's index order: by name hash with its bits rotated right by 8.
fn index_key(hash: u32) -> u32 {
    hash.rotate_right(8)
}

pub fn parse(b: &[u8]) -> Result<RelFile> {
    let mut r = Reader { b, pos: 0 };
    let kind = r.u32()?;
    let len = r.count(1)?;
    let data = b[r.pos..r.pos + len].to_vec();
    r.pos += len;
    let names_len = r.u32()? as usize;
    let names_count = r.count(4)?;
    let names_start = r.pos;
    let mut offsets = Vec::with_capacity(names_count);
    for _ in 0..names_count {
        offsets.push(r.u32()?);
    }
    let mut names = Vec::with_capacity(names_count);
    for _ in 0..names_count {
        let end = b[r.pos..]
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| FormatError::new("an audio container name is not terminated"))?;
        names.push(String::from_utf8_lossy(&b[r.pos..r.pos + end]).into_owned());
        r.pos += end + 1;
    }
    if names_count > 0 && names_len != r.pos - names_start + 4 {
        return Err(FormatError::new("the audio container name table has an unexpected size"));
    }
    let item_count = r.count(12)?;
    // audioconfig.dat4.rel stores names instead of hashes; it is never an add-on file.
    if kind == 4 && names_len == 4 && item_count > 0 {
        return Err(FormatError::new("audioconfig files are not supported"));
    }
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        let item = RelItem { hash: r.u32()?, offset: r.u32()?, length: r.u32()? };
        if item.offset < 4 || item.offset as u64 + item.length as u64 > len as u64 {
            return Err(FormatError::new("an audio item lies outside the data block"));
        }
        items.push(item);
    }
    let table = |r: &mut Reader| -> Result<Vec<u32>> {
        let n = r.count(4)?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let o = r.u32()?;
            if o < 12 || o as u64 + 4 > 8 + len as u64 {
                return Err(FormatError::new("an audio reference points outside the data block"));
            }
            v.push(o);
        }
        Ok(v)
    };
    let hash_offsets = table(&mut r)?;
    let pack_offsets = table(&mut r)?;
    if r.pos != b.len() {
        return Err(FormatError::new("the audio file has unexpected bytes at the end"));
    }
    Ok(RelFile { kind, data, names, items, hash_offsets, pack_offsets })
}

pub fn write(f: &RelFile) -> Vec<u8> {
    let mut o = Vec::with_capacity(f.data.len() + 64 + f.items.len() * 12);
    let put = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_le_bytes());
    put(&mut o, f.kind);
    put(&mut o, f.data.len() as u32);
    o.extend_from_slice(&f.data);
    let text: usize = f.names.iter().map(|n| n.len() + 1).sum();
    put(&mut o, if f.names.is_empty() { 4 } else { (4 + 4 * f.names.len() + text) as u32 });
    put(&mut o, f.names.len() as u32);
    let mut at = 0u32;
    for n in &f.names {
        put(&mut o, at);
        at += n.len() as u32 + 1;
    }
    for n in &f.names {
        o.extend_from_slice(n.as_bytes());
        o.push(0);
    }
    put(&mut o, f.items.len() as u32);
    for i in &f.items {
        put(&mut o, i.hash);
        put(&mut o, i.offset);
        put(&mut o, i.length);
    }
    for table in [&f.hash_offsets, &f.pack_offsets] {
        put(&mut o, table.len() as u32);
        for &v in table {
            put(&mut o, v);
        }
    }
    o
}

/// Split inputs (in load order) into as few groups as possible that [`merge`] accepts. An input
/// that defines an object differently from an earlier one goes to a group after the earlier one's,
/// so every pair of conflicting definitions keeps its original order (groups load in order).
/// Returns input indexes per group, each in input order.
pub fn group(inputs: &[(String, RelFile)]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_of = Vec::with_capacity(inputs.len());
    // name hash -> every (input, item bytes) defining it
    let mut defined: std::collections::HashMap<u32, Vec<(usize, &[u8])>> = Default::default();
    for (i, (_, f)) in inputs.iter().enumerate() {
        let bytes = |it: &RelItem| f.data.get(it.offset as usize..(it.offset + it.length) as usize).unwrap_or(&[]);
        let after = f
            .items
            .iter()
            .flat_map(|it| {
                let earlier = defined.get(&it.hash).map(Vec::as_slice).unwrap_or(&[]);
                differs(earlier, i, bytes(it)).map(|j| group_of[j] + 1).collect::<Vec<usize>>()
            })
            .max()
            .unwrap_or(0);
        if after == groups.len() {
            groups.push(Vec::new());
        }
        groups[after].push(i);
        group_of.push(after);
        for it in &f.items {
            defined.entry(it.hash).or_default().push((i, bytes(it)));
        }
    }
    groups
}

/// Earlier inputs (other than `this`) that define a name but with none of their entries equal to `bytes`.
fn differs<'a>(earlier: &'a [(usize, &[u8])], this: usize, bytes: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let mut seen = Vec::new();
    earlier.iter().filter_map(move |&(j, _)| {
        if j == this || seen.contains(&j) {
            return None;
        }
        seen.push(j);
        (!earlier.iter().any(|&(x, b)| x == j && b == bytes)).then_some(j)
    })
}

/// What a merge did, for the pack report.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MergeReport {
    /// Items defined identically by more than one input, kept once.
    pub identical_duplicates: usize,
}

/// Join several files of one mergeable type. Each input's items keep their bytes and their
/// alignment (the block is placed at the same position modulo 16); indexes, reference tables and
/// container names are combined. Two inputs defining one name differently is an error, naming both.
pub fn merge(inputs: &[(String, RelFile)]) -> Result<(RelFile, MergeReport)> {
    let Some((_, first)) = inputs.first() else {
        return Err(FormatError::new("nothing to merge"));
    };
    if !MERGEABLE.contains(&first.kind) {
        return Err(FormatError::new(format!("dat{} audio files cannot be merged", first.kind)));
    }
    let mut out = RelFile {
        kind: first.kind,
        data: first.data.get(..4).map(<[u8]>::to_vec).unwrap_or_else(|| vec![0; 4]),
        names: Vec::new(),
        items: Vec::new(),
        hash_offsets: Vec::new(),
        pack_offsets: Vec::new(),
    };
    let mut report = MergeReport::default();
    // name hash -> every (input, item bytes) defining it. A file may define one name twice itself;
    // those entries are kept as they are, in their order, as the game sees them in that file.
    let mut defined: std::collections::HashMap<u32, Vec<(usize, &[u8])>> = Default::default();
    for (k, (label, f)) in inputs.iter().enumerate() {
        if f.kind != out.kind {
            return Err(FormatError::new(format!("{label} is a dat{} file, not dat{}", f.kind, out.kind)));
        }
        if f.data.len() < 4 {
            return Err(FormatError::new(format!("{label} has no data block")));
        }
        while out.data.len() % 16 != 4 {
            out.data.push(0);
        }
        let shift = out.data.len() as u32 - 4;
        out.data.extend_from_slice(&f.data[4..]);
        for item in &f.items {
            let bytes = &f.data[item.offset as usize..(item.offset + item.length) as usize];
            let earlier = defined.get(&item.hash).map(Vec::as_slice).unwrap_or(&[]);
            if let Some(other) = differs(earlier, k, bytes).next() {
                return Err(FormatError::new(format!(
                    "{} and {label} both define audio object {:#010x} differently",
                    inputs[other].0, item.hash
                )));
            }
            if earlier.iter().any(|(j, _)| *j != k) {
                report.identical_duplicates += 1;
                continue;
            }
            defined.entry(item.hash).or_default().push((k, bytes));
            out.items.push(RelItem { offset: item.offset + shift, ..*item });
        }
        out.hash_offsets.extend(f.hash_offsets.iter().map(|o| o + shift));
        out.pack_offsets.extend(f.pack_offsets.iter().map(|o| o + shift));
        for n in &f.names {
            if !out.names.contains(n) {
                out.names.push(n.clone());
            }
        }
    }
    // Stable: a name a file defines twice keeps its entries in that file's order.
    out.items.sort_by_key(|i| index_key(i.hash));
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joaat(s: &str) -> u32 {
        let mut h: u32 = 0;
        for c in s.bytes() {
            h = h.wrapping_add(c.to_ascii_lowercase() as u32);
            h = h.wrapping_add(h << 10);
            h ^= h >> 6;
        }
        h = h.wrapping_add(h << 3);
        h ^= h >> 11;
        h.wrapping_add(h << 15)
    }

    /// A small dat54-like file: `n` items of `len` bytes, each with one reference and one container field.
    fn sample(tag: &str, n: u32, len: u32) -> RelFile {
        let mut data = vec![0xAB, 0xCD, 0x01, 0x00];
        let (mut items, mut hashes, mut packs) = (vec![], vec![], vec![]);
        for i in 0..n {
            let offset = data.len() as u32;
            let mut body = vec![i as u8; len as usize];
            body[0..4].copy_from_slice(&joaat(&format!("{tag}_child{i}")).to_le_bytes());
            body[4..8].copy_from_slice(&joaat(&format!("dlc_{tag}/{tag}")).to_le_bytes());
            data.extend_from_slice(&body);
            items.push(RelItem { hash: joaat(&format!("{tag}_{i}")), offset, length: len });
            hashes.push(8 + offset);
            packs.push(8 + offset + 4);
        }
        items.sort_by_key(|i| index_key(i.hash));
        RelFile { kind: 54, data, names: vec![format!("DLC_{tag}\\{tag}")], items, hash_offsets: hashes, pack_offsets: packs }
    }

    fn field(f: &RelFile, file_offset: u32) -> u32 {
        let o = file_offset as usize - 8;
        u32::from_le_bytes(f.data[o..o + 4].try_into().unwrap())
    }

    #[test]
    fn write_then_parse_is_identical() {
        let f = sample("a", 5, 13);
        let bytes = write(&f);
        assert_eq!(parse(&bytes).unwrap(), f);
        assert_eq!(write(&parse(&bytes).unwrap()), bytes);
    }

    #[test]
    fn merged_items_keep_bytes_alignment_and_references() {
        let (a, b) = (sample("a", 3, 13), sample("b", 4, 10));
        let (m, report) = merge(&[("a".into(), a.clone()), ("b".into(), b.clone())]).unwrap();
        assert_eq!(report, MergeReport::default());
        assert_eq!(m.items.len(), 7);
        assert_eq!(m.names, vec!["DLC_a\\a".to_string(), "DLC_b\\b".to_string()]);
        let keys: Vec<_> = m.items.iter().map(|i| index_key(i.hash)).collect();
        assert!(keys.windows(2).all(|w| w[0] <= w[1]), "index must stay sorted for the game's search");
        for src in [&a, &b] {
            for it in &src.items {
                let mi = m.items.iter().find(|x| x.hash == it.hash).unwrap();
                assert_eq!(mi.offset % 16, it.offset % 16);
                assert_eq!(
                    &m.data[mi.offset as usize..(mi.offset + mi.length) as usize],
                    &src.data[it.offset as usize..(it.offset + it.length) as usize]
                );
            }
            let refs: Vec<_> = src.hash_offsets.iter().map(|&o| field(src, o)).collect();
            assert!(refs.iter().all(|r| m.hash_offsets.iter().any(|&o| field(&m, o) == *r)));
        }
        assert_eq!(m.hash_offsets.len(), 7);
        assert!(m.pack_offsets.iter().all(|&o| [joaat("dlc_a/a"), joaat("dlc_b/b")].contains(&field(&m, o))));
        assert_eq!(parse(&write(&m)).unwrap(), m);
    }

    #[test]
    fn identical_duplicates_are_kept_once_and_different_ones_refused() {
        let a = sample("a", 2, 12);
        let (m, report) = merge(&[("one".into(), a.clone()), ("two".into(), a.clone())]).unwrap();
        assert_eq!((m.items.len(), report.identical_duplicates), (2, 2));
        let mut changed = a.clone();
        let o = changed.items[0].offset as usize;
        changed.data[o + 9] ^= 0xFF;
        let err = merge(&[("one".into(), a), ("two".into(), changed)]).unwrap_err().to_string();
        assert!(err.contains("one and two both define"), "{err}");
    }

    #[test]
    fn a_name_one_file_defines_twice_is_kept_twice_in_order() {
        let mut a = sample("a", 2, 12);
        let dup = RelItem { hash: a.items[0].hash, ..a.items[1] };
        a.items.push(dup);
        let order: Vec<_> = a.items.iter().filter(|i| i.hash == dup.hash).map(|i| i.offset).collect();
        let (m, report) = merge(&[("a".into(), a.clone()), ("b".into(), sample("b", 1, 12))]).unwrap();
        assert_eq!(report.identical_duplicates, 0);
        let merged: Vec<_> = m.items.iter().filter(|i| i.hash == dup.hash).map(|i| i.offset).collect();
        assert_eq!(merged, order, "same entries, same order, same offsets (a is first)");
        assert_eq!(group(&[("a".into(), a.clone()), ("a".into(), a)]), vec![vec![0, 1]]);
    }

    #[test]
    fn conflicting_files_go_to_later_groups_and_every_group_merges() {
        let a = sample("a", 2, 12);
        let b = sample("b", 2, 12);
        let mut a2 = a.clone();
        let o = a2.items[0].offset as usize;
        a2.data[o + 9] ^= 0xFF;
        let mut a3 = a2.clone();
        let o = a3.items[0].offset as usize;
        a3.data[o + 9] ^= 0x0F;
        let inputs: Vec<(String, RelFile)> =
            [("a", a.clone()), ("b", b), ("a2", a2), ("a-again", a), ("a3", a3)].into_iter().map(|(l, f)| (l.to_string(), f)).collect();
        let groups = group(&inputs);
        // "a-again" repeats a, but must still load after a2, which redefined it.
        assert_eq!(groups, vec![vec![0, 1], vec![2], vec![3], vec![4]]);
        for g in &groups {
            let part: Vec<_> = g.iter().map(|&i| inputs[i].clone()).collect();
            merge(&part).unwrap();
        }
    }

    #[test]
    fn malformed_files_and_mixed_types_are_refused() {
        let bytes = write(&sample("a", 2, 12));
        for cut in [3, 9, bytes.len() - 1] {
            assert!(parse(&bytes[..cut]).is_err());
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(parse(&extra).is_err());
        let mut game = sample("g", 1, 8);
        game.kind = 151;
        assert!(merge(&[("a".into(), sample("a", 1, 8)), ("g".into(), game)]).is_err());
        let mut speech = sample("s", 1, 8);
        speech.kind = 4;
        assert!(merge(&[("s".into(), speech)]).is_err());
    }
}
