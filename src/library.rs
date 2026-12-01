//! Local beatmap library: importing `.osz` archives, `.osu` files and whole folders, plus a cached
//! index so that starting the game never has to re-read or re-rate any map.

use crate::beatmap::{Beatmap, ObjKind};
use crate::pp;
use crate::settings::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

const MAX_OSU_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;
const MAX_OSU_PER_SET: usize = 400;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MapEntry {
    /// MD5 of the .osu file: the same id the official client uses for a difficulty.
    pub md5: String,
    pub dir: String,
    pub file: String,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub version: String,
    pub source: String,
    pub tags: String,
    pub audio: String,
    pub background: Option<String>,
    pub preview_ms: i64,
    pub stars: f64,
    pub bpm: f64,
    pub length_ms: u64,
    pub cs: f32,
    pub ar: f32,
    pub od: f32,
    pub hp: f32,
    pub circles: u32,
    pub sliders: u32,
    pub spinners: u32,
    pub size: u64,
    #[serde(skip)]
    pub haystack: String,
}

impl MapEntry {
    pub fn osu_path(&self) -> PathBuf {
        Path::new(&self.dir).join(&self.file)
    }

    pub fn audio_path(&self) -> Option<PathBuf> {
        resolve_file(Path::new(&self.dir), &self.audio)
    }

    pub fn background_path(&self) -> Option<PathBuf> {
        self.background.as_ref().and_then(|b| resolve_file(Path::new(&self.dir), b))
    }

    pub fn key(&self) -> String {
        format!("{}|{}", self.dir, self.file)
    }

    pub fn object_count(&self) -> u32 {
        self.circles + self.sliders + self.spinners
    }

    pub fn build_haystack(&mut self) {
        self.haystack =
            format!("{} {} {} {} {} {}", self.artist, self.title, self.creator, self.version, self.source, self.tags).to_lowercase();
    }

    /// Every whitespace separated search term must occur somewhere in the metadata.
    pub fn matches(&self, query_lower: &str) -> bool {
        query_lower.split_whitespace().all(|t| self.haystack.contains(t))
    }
}

/// Finds `name` inside `dir` ignoring case (beatmaps are authored on case-insensitive systems).
pub fn resolve_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let mut cur = dir.to_path_buf();
    for comp in name.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return None;
        }
        let direct = cur.join(comp);
        if direct.exists() {
            cur = direct;
            continue;
        }
        let lower = comp.to_lowercase();
        let found = fs::read_dir(&cur).ok()?.filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().to_lowercase() == lower)?;
        cur = found.path();
    }
    cur.is_file().then_some(cur)
}

pub fn md5_hex(bytes: &[u8]) -> String {
    format!("{:x}", md5::compute(bytes))
}

/// Parses a `.osu` file into an index entry (this includes the star rating).
pub fn analyze(dir: &Path, file: &str, bytes: &[u8]) -> Result<MapEntry, String> {
    let bm = Beatmap::parse_bytes(bytes)?;
    if bm.mode != 0 {
        return Err("not an osu!standard beatmap".into());
    }
    if bm.audio_file.trim().is_empty() {
        return Err("beatmap has no audio file".into());
    }
    let stars = pp::star_rating(bytes)?;
    let (mut circles, mut sliders, mut spinners) = (0, 0, 0);
    for o in &bm.objects {
        match o.kind {
            ObjKind::Circle => circles += 1,
            ObjKind::Slider(_) => sliders += 1,
            ObjKind::Spinner { .. } => spinners += 1,
        }
    }
    let mut e = MapEntry {
        md5: md5_hex(bytes),
        dir: dir.to_string_lossy().into_owned(),
        file: file.to_string(),
        title: bm.title.clone(),
        artist: bm.artist.clone(),
        creator: bm.creator.clone(),
        version: bm.version.clone(),
        source: bm.source.clone(),
        tags: bm.tags.clone(),
        audio: bm.audio_file.clone(),
        background: bm.background.clone(),
        preview_ms: bm.preview_time as i64,
        stars: if stars.is_finite() { stars } else { 0.0 },
        bpm: bm.bpm(),
        length_ms: bm.last_time().max(0.0) as u64,
        cs: bm.cs,
        ar: bm.ar,
        od: bm.od,
        hp: bm.hp,
        circles,
        sliders,
        spinners,
        size: bytes.len() as u64,
        haystack: String::new(),
    };
    e.build_haystack();
    Ok(e)
}

// ------------------------------------------------------------------ import

/// What is already in the library, so re-imports are fast and do not duplicate anything.
#[derive(Default, Debug, Clone)]
pub struct Known {
    /// `dir|file` -> size of the .osu file
    pub keys: HashMap<String, u64>,
    pub md5: HashSet<String>,
}

#[derive(Default, Debug)]
pub struct ImportReport {
    pub added: Vec<MapEntry>,
    pub sets: usize,
    pub skipped_known: usize,
    pub errors: Vec<String>,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        if !self.added.is_empty() {
            let mut s = format!(
                "Imported {} beatmap{} from {} set{}",
                self.added.len(),
                if self.added.len() == 1 { "" } else { "s" },
                self.sets,
                if self.sets == 1 { "" } else { "s" }
            );
            if !self.errors.is_empty() {
                s.push_str(&format!(" ({} skipped)", self.errors.len()));
            }
            s
        } else if self.skipped_known > 0 && self.errors.is_empty() {
            "Already in your library".to_string()
        } else if let Some(e) = self.errors.first() {
            format!("Nothing imported: {e}")
        } else {
            "Nothing to import".to_string()
        }
    }

    fn finish(mut self) -> Self {
        let dirs: HashSet<&str> = self.added.iter().map(|m| m.dir.as_str()).collect();
        self.sets = dirs.len();
        self
    }
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().map(|e| e.to_string_lossy().eq_ignore_ascii_case(ext)).unwrap_or(false)
}

fn sanitize_dir_name(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_alphanumeric() || " -_().,'&![]+#@".contains(c) { c } else { '_' }).collect();
    let t = cleaned.trim().trim_matches('.').trim();
    let t: String = t.chars().take(110).collect();
    if t.is_empty() {
        "beatmap".into()
    } else {
        t
    }
}

fn norm_name(s: &str) -> String {
    s.replace('\\', "/").trim_start_matches("./").to_lowercase()
}

/// Imports a `.osz` / `.osu` file or a folder. Safe to call from a worker thread.
pub fn import_path(path: &Path, songs_dir: &Path, known: &Known) -> ImportReport {
    let mut rep = ImportReport::default();
    if path.is_dir() {
        if scan_set_dir(path, known, &mut rep) == 0 {
            let mut children: Vec<PathBuf> = match fs::read_dir(path) {
                Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
                Err(e) => {
                    rep.errors.push(format!("{}: {e}", path.display()));
                    Vec::new()
                }
            };
            children.sort();
            for c in children {
                if c.is_dir() {
                    scan_set_dir(&c, known, &mut rep);
                } else if has_ext(&c, "osz") {
                    if let Err(e) = import_osz(&c, songs_dir, known, &mut rep) {
                        rep.errors.push(e);
                    }
                }
            }
        }
    } else if has_ext(path, "osz") {
        if let Err(e) = import_osz(path, songs_dir, known, &mut rep) {
            rep.errors.push(e);
        }
    } else if has_ext(path, "osu") {
        // Importing one difficulty imports its whole folder, like the official client does.
        match path.parent() {
            Some(parent) => {
                scan_set_dir(parent, known, &mut rep);
            }
            None => rep.errors.push("cannot import this file".into()),
        }
    } else {
        rep.errors.push(format!(
            "{}: unsupported file (drop .osz, .osu or a folder)",
            path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        ));
    }
    rep.finish()
}

/// Indexes the `.osu` files of one folder in place. Returns how many `.osu` files it contains.
fn scan_set_dir(dir: &Path, known: &Known, rep: &mut ImportReport) -> usize {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    let mut found = 0;
    let mut files: Vec<(String, u64)> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() || !has_ext(&p, "osu") {
            continue;
        }
        found += 1;
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        files.push((e.file_name().to_string_lossy().into_owned(), size));
    }
    files.sort();
    for (file, size) in files {
        let key = format!("{}|{}", dir.to_string_lossy(), file);
        if known.keys.get(&key) == Some(&size) {
            rep.skipped_known += 1;
            continue;
        }
        if size > MAX_OSU_BYTES {
            rep.errors.push(format!("{file}: file too large"));
            continue;
        }
        match fs::read(dir.join(&file)) {
            Ok(bytes) => match analyze(dir, &file, &bytes) {
                Ok(e) => rep.added.push(e),
                Err(m) => rep.errors.push(format!("{file}: {m}")),
            },
            Err(e) => rep.errors.push(format!("{file}: {e}")),
        }
    }
    found
}

fn import_osz(path: &Path, songs_dir: &Path, known: &Known, rep: &mut ImportReport) -> Result<(), String> {
    let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file = File::open(path).map_err(|e| format!("{label}: {e}"))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| format!("{label}: not a valid .osz ({e})"))?;

    // Pass 1: read the .osu files (never trusting entry names that escape the target folder).
    let mut osus: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for i in 0..zip.len() {
        let Ok(mut f) = zip.by_index(i) else { continue };
        if f.is_dir() {
            continue;
        }
        let Some(rel) = f.enclosed_name() else { continue };
        if !has_ext(&rel, "osu") || f.size() > MAX_OSU_BYTES {
            continue;
        }
        if osus.len() >= MAX_OSU_PER_SET {
            break;
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        if f.by_ref().take(MAX_OSU_BYTES).read_to_end(&mut buf).is_ok() {
            osus.push((rel, buf));
        }
    }
    if osus.is_empty() {
        return Err(format!("{label}: the archive contains no beatmaps"));
    }
    if osus.iter().all(|(_, b)| known.md5.contains(&md5_hex(b))) {
        rep.skipped_known += osus.len();
        return Ok(());
    }

    // Only the files a beatmap actually uses are extracted: audio and background image.
    let mut needed: HashSet<String> = HashSet::new();
    for (_, b) in &osus {
        if let Ok(bm) = Beatmap::parse_bytes(b) {
            needed.insert(norm_name(&bm.audio_file));
            if let Some(bg) = &bm.background {
                needed.insert(norm_name(bg));
            }
        }
    }

    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let set_dir = songs_dir.join(sanitize_dir_name(&stem));
    fs::create_dir_all(&set_dir).map_err(|e| format!("{label}: {e}"))?;

    for i in 0..zip.len() {
        let Ok(f) = zip.by_index(i) else { continue };
        if f.is_dir() || f.size() > MAX_ASSET_BYTES {
            continue;
        }
        let Some(rel) = f.enclosed_name() else { continue };
        if !needed.contains(&norm_name(&rel.to_string_lossy())) {
            continue;
        }
        let out_path = set_dir.join(&rel);
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut out) = File::create(&out_path) {
            let mut limited = f.take(MAX_ASSET_BYTES);
            if std::io::copy(&mut limited, &mut out).is_err() {
                rep.errors.push(format!("{label}: could not extract {}", rel.display()));
            }
        }
    }

    for (rel, bytes) in osus {
        let out_path = set_dir.join(&rel);
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::write(&out_path, &bytes) {
            rep.errors.push(format!("{}: {e}", rel.display()));
            continue;
        }
        let dir = out_path.parent().unwrap_or(&set_dir);
        let name = out_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match analyze(dir, &name, &bytes) {
            Ok(e) => rep.added.push(e),
            Err(m) => rep.errors.push(format!("{name}: {m}")),
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ library

#[derive(Clone, Debug)]
pub struct MapSet {
    pub dir: String,
    /// Indices into `Library::maps`, easiest first.
    pub maps: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Artist,
    Title,
    Creator,
    Difficulty,
}

impl SortBy {
    pub fn from_name(s: &str) -> SortBy {
        match s {
            "title" => SortBy::Title,
            "creator" => SortBy::Creator,
            "difficulty" => SortBy::Difficulty,
            _ => SortBy::Artist,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            SortBy::Artist => "artist",
            SortBy::Title => "title",
            SortBy::Creator => "creator",
            SortBy::Difficulty => "difficulty",
        }
    }
    pub fn next(self) -> SortBy {
        match self {
            SortBy::Artist => SortBy::Title,
            SortBy::Title => SortBy::Creator,
            SortBy::Creator => SortBy::Difficulty,
            SortBy::Difficulty => SortBy::Artist,
        }
    }
}

/// Maps imported into `<data>/songs/<set>` are stored with absolute paths. When the whole game folder is moved
/// (a USB stick that gets another drive letter, a renamed folder) those paths no longer exist: find the set again
/// under the current songs folder. Entries that point elsewhere (an indexed osu! Songs folder) are left alone.
pub fn rebase_dirs(maps: &mut [MapEntry], songs_dir: &Path) {
    let mut cache: HashMap<String, Option<String>> = HashMap::new();
    for m in maps.iter_mut() {
        let fixed = cache
            .entry(m.dir.clone())
            .or_insert_with(|| {
                if Path::new(&m.dir).is_dir() {
                    return None;
                }
                let comps: Vec<&str> = m.dir.split(|c| c == '/' || c == '\\').filter(|c| !c.is_empty()).collect();
                let at = comps.iter().rposition(|c| c.eq_ignore_ascii_case("songs"))?;
                let rest = &comps[at + 1..];
                if rest.is_empty() {
                    return None;
                }
                let cand = rest.iter().fold(songs_dir.to_path_buf(), |p, c| p.join(c));
                cand.is_dir().then(|| cand.to_string_lossy().into_owned())
            })
            .clone();
        if let Some(d) = fixed {
            m.dir = d;
        }
    }
}

pub struct Library {
    pub maps: Vec<MapEntry>,
    pub songs_dir: PathBuf,
    index_path: PathBuf,
}

impl Library {
    pub fn load(data_dir: &Path) -> Library {
        let index_path = data_dir.join("library.json");
        let mut maps: Vec<MapEntry> = match fs::read(&index_path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                let _ = fs::rename(&index_path, index_path.with_extension("json.bad"));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        let songs_dir = data_dir.join("songs");
        rebase_dirs(&mut maps, &songs_dir);
        for m in &mut maps {
            m.build_haystack();
        }
        Library { maps, songs_dir, index_path }
    }

    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec(&self.maps) {
            let _ = write_atomic(&self.index_path, &b);
        }
    }

    pub fn known(&self) -> Known {
        Known { keys: self.maps.iter().map(|m| (m.key(), m.size)).collect(), md5: self.maps.iter().map(|m| m.md5.clone()).collect() }
    }

    /// Adds new entries (replacing entries that point at the same file). Returns how many changed.
    pub fn merge(&mut self, added: Vec<MapEntry>) -> usize {
        let mut idx: HashMap<String, usize> = self.maps.iter().enumerate().map(|(i, m)| (m.key(), i)).collect();
        let mut changed = 0;
        for e in added {
            match idx.get(&e.key()) {
                Some(&i) => {
                    if self.maps[i] != e {
                        self.maps[i] = e;
                        changed += 1;
                    }
                }
                None => {
                    idx.insert(e.key(), self.maps.len());
                    self.maps.push(e);
                    changed += 1;
                }
            }
        }
        changed
    }

    pub fn remove_key(&mut self, key: &str) {
        self.maps.retain(|m| m.key() != key);
    }

    pub fn find_md5(&self, md5: &str) -> Option<usize> {
        self.maps.iter().position(|m| m.md5 == md5)
    }

    /// Beatmap sets (one per folder) in display order; only maps matching `query` are included.
    pub fn sets(&self, sort: SortBy, query: &str) -> Vec<MapSet> {
        let q = query.trim().to_lowercase();
        let mut by_dir: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, m) in self.maps.iter().enumerate() {
            if q.is_empty() || m.matches(&q) {
                by_dir.entry(m.dir.as_str()).or_default().push(i);
            }
        }
        let mut sets: Vec<MapSet> = by_dir
            .into_iter()
            .map(|(dir, mut maps)| {
                maps.sort_by(|&a, &b| {
                    self.maps[a]
                        .stars
                        .partial_cmp(&self.maps[b].stars)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| self.maps[a].version.cmp(&self.maps[b].version))
                });
                MapSet { dir: dir.to_string(), maps }
            })
            .collect();
        let key = |s: &MapSet| -> (String, String) {
            let m = &self.maps[s.maps[0]];
            match sort {
                SortBy::Artist => (m.artist.to_lowercase(), m.title.to_lowercase()),
                SortBy::Title => (m.title.to_lowercase(), m.artist.to_lowercase()),
                SortBy::Creator => (m.creator.to_lowercase(), m.title.to_lowercase()),
                SortBy::Difficulty => {
                    let top = s.maps.iter().map(|&i| self.maps[i].stars).fold(0.0f64, f64::max);
                    (format!("{:09.3}", top), m.title.to_lowercase())
                }
            }
        };
        sets.sort_by(|a, b| key(a).cmp(&key(b)));
        sets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::temp_dir;
    use std::io::Write;

    fn osu_text(title: &str, version: &str, audio: &str, n: usize) -> String {
        let mut s = format!(
            "osu file format v14\n[General]\nAudioFilename: {audio}\nPreviewTime: 2000\nMode: 0\n[Metadata]\nTitle:{title}\nArtist:Artist\nCreator:Mapper\nVersion:{version}\nTags:rock metal\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n[Events]\n0,0,\"bg.JPG\",0,0\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n"
        );
        for i in 0..n {
            let x = if i % 2 == 0 { 80 } else { 430 };
            s.push_str(&format!("{x},{},{},1,0\n", 60 + (i * 37) % 260, 1000 + i * 200));
        }
        s
    }

    #[test]
    fn moved_game_folder_finds_its_maps_again() {
        let d = temp_dir("rebase");
        let songs = d.join("songs");
        fs::create_dir_all(songs.join("123 Artist - Title")).unwrap();
        let bytes = osu_text("T", "Hard", "a.mp3", 3).into_bytes();
        let mut moved = analyze(Path::new("E:\\osu-offline\\data\\songs\\123 Artist - Title"), "a.osu", &bytes).unwrap();
        let mut outside = analyze(Path::new("/elsewhere/osu/Songs/other"), "b.osu", &bytes).unwrap();
        let mut maps = vec![moved.clone(), outside.clone()];
        rebase_dirs(&mut maps, &songs);
        moved.dir = songs.join("123 Artist - Title").to_string_lossy().into_owned();
        assert_eq!(maps[0].dir, moved.dir);
        outside.dir = "/elsewhere/osu/Songs/other".into();
        assert_eq!(maps[1].dir, outside.dir);
        let _ = fs::remove_dir_all(d);
    }

    fn make_osz(path: &Path, entries: &[(&str, Vec<u8>)]) {
        let f = File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn imports_osz_extracts_only_needed_files_and_dedupes() {
        let d = temp_dir("osz");
        let songs = d.join("songs");
        let osz = d.join("12345 Artist - Song.osz");
        make_osz(
            &osz,
            &[
                ("easy.osu", osu_text("Song", "Easy", "Audio.MP3", 60).into_bytes()),
                ("hard.osu", osu_text("Song", "Hard", "Audio.MP3", 120).into_bytes()),
                ("audio.mp3", vec![1, 2, 3, 4]),
                ("bg.jpg", vec![9, 9]),
                ("video.avi", vec![7; 1000]),
                ("sb/sprite.png", vec![5]),
                ("run.exe", vec![0; 10]),
            ],
        );
        let rep = import_path(&osz, &songs, &Known::default());
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.added.len(), 2);
        assert_eq!(rep.sets, 1);
        let set_dir = songs.join("12345 Artist - Song");
        assert!(set_dir.join("audio.mp3").is_file());
        assert!(set_dir.join("bg.jpg").is_file());
        assert!(!set_dir.join("video.avi").exists(), "unneeded media must not be extracted");
        assert!(!set_dir.join("run.exe").exists());
        assert!(!set_dir.join("sb").exists());

        let e = rep.added.iter().find(|m| m.version == "Hard").unwrap();
        assert_eq!(e.circles, 120);
        assert!(e.stars > 0.0);
        assert_eq!(e.preview_ms, 2000);
        assert!(e.audio_path().unwrap().ends_with("audio.mp3"), "case-insensitive audio lookup");
        assert!(e.background_path().unwrap().ends_with("bg.jpg"));
        assert_eq!(e.md5.len(), 32);

        // library merge + persistence
        let mut lib = Library::load(&d);
        assert_eq!(lib.merge(rep.added), 2);
        lib.save();
        let lib2 = Library::load(&d);
        assert_eq!(lib2.maps.len(), 2);
        assert!(lib2.maps[0].matches("rock"));

        // importing the same archive again is a no-op
        let rep2 = import_path(&osz, &songs, &lib2.known());
        assert!(rep2.added.is_empty());
        assert_eq!(rep2.skipped_known, 2);
        assert_eq!(rep2.summary(), "Already in your library");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn zip_slip_entries_cannot_escape() {
        let d = temp_dir("slip");
        let songs = d.join("songs");
        let osz = d.join("evil.osz");
        make_osz(
            &osz,
            &[
                ("ok.osu", osu_text("Song", "Normal", "../../evil.mp3", 30).into_bytes()),
                ("../../evil.mp3", vec![1]),
                ("../escape.osu", osu_text("Evil", "X", "a.mp3", 30).into_bytes()),
                ("/abs/path.osu", osu_text("Evil", "Y", "a.mp3", 30).into_bytes()),
            ],
        );
        let rep = import_path(&osz, &songs, &Known::default());
        // `../escape.osu` is dropped entirely; a leading `/` is treated as relative to the set folder.
        assert_eq!(rep.added.len(), 2, "{:?}", rep.errors);
        assert!(!d.parent().unwrap().join("evil.mp3").exists());
        assert!(!d.join("evil.mp3").exists());
        assert!(!d.join("escape.osu").exists());
        assert!(!songs.join("escape.osu").exists());
        // whatever was written must be inside the songs folder (the archive itself is the only other file)
        fn walk(p: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(p).unwrap().flatten() {
                let q = e.path();
                if q.is_dir() {
                    walk(&q, out);
                } else {
                    out.push(q);
                }
            }
        }
        let mut files = Vec::new();
        walk(&d, &mut files);
        for f in files {
            assert!(f == osz || f.starts_with(&songs), "unexpected file outside songs dir: {}", f.display());
        }
        for e in &rep.added {
            assert!(Path::new(&e.dir).starts_with(&songs));
            // the escaping audio reference is never resolved
            assert!(e.audio_path().is_none());
        }
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn rejects_non_standard_and_broken_input() {
        let d = temp_dir("bad");
        let songs = d.join("songs");
        let mania = osu_text("M", "4K", "a.mp3", 10).replace("Mode: 0", "Mode: 3");
        let osz = d.join("mixed.osz");
        make_osz(&osz, &[("mania.osu", mania.into_bytes()), ("std.osu", osu_text("S", "N", "a.mp3", 40).into_bytes())]);
        let rep = import_path(&osz, &songs, &Known::default());
        assert_eq!(rep.added.len(), 1);
        assert_eq!(rep.errors.len(), 1);
        assert!(rep.errors[0].contains("standard"));

        let not_zip = d.join("fake.osz");
        fs::write(&not_zip, b"this is not a zip").unwrap();
        let rep = import_path(&not_zip, &songs, &Known::default());
        assert!(rep.added.is_empty() && rep.errors.len() == 1);
        assert!(rep.summary().starts_with("Nothing imported"));

        let txt = d.join("notes.txt");
        fs::write(&txt, b"hi").unwrap();
        assert_eq!(import_path(&txt, &songs, &Known::default()).errors.len(), 1);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn folder_import_indexes_in_place_and_detects_changes() {
        let d = temp_dir("folder");
        let songs = d.join("songs");
        let root = d.join("Songs");
        for (i, name) in ["100 A - One", "101 B - Two"].iter().enumerate() {
            let set = root.join(name);
            fs::create_dir_all(&set).unwrap();
            fs::write(set.join("a.osu"), osu_text(&format!("T{i}"), "Normal", "a.mp3", 50)).unwrap();
            fs::write(set.join("b.osu"), osu_text(&format!("T{i}"), "Insane", "a.mp3", 90)).unwrap();
            fs::write(set.join("a.mp3"), [0u8; 8]).unwrap();
        }
        let rep = import_path(&root, &songs, &Known::default());
        assert_eq!(rep.added.len(), 4, "{:?}", rep.errors);
        assert_eq!(rep.sets, 2);
        assert!(!songs.exists(), "folder import must not copy anything");

        let mut lib = Library::load(&d);
        lib.merge(rep.added);
        let sets = lib.sets(SortBy::Title, "");
        assert_eq!(sets.len(), 2);
        assert_eq!(lib.maps[sets[0].maps[0]].title, "T0");
        // easiest first
        assert!(lib.maps[sets[0].maps[0]].stars <= lib.maps[sets[0].maps[1]].stars);

        // unchanged files are skipped on rescan, a modified one is re-read
        let rep2 = import_path(&root, &songs, &lib.known());
        assert!(rep2.added.is_empty() && rep2.skipped_known == 4);
        fs::write(root.join("100 A - One").join("a.osu"), osu_text("T0", "Normal", "a.mp3", 70)).unwrap();
        let rep3 = import_path(&root, &songs, &lib.known());
        assert_eq!(rep3.added.len(), 1);
        assert_eq!(lib.merge(rep3.added), 1);
        assert_eq!(lib.maps.len(), 4, "same file replaces, never duplicates");

        // search
        assert_eq!(lib.sets(SortBy::Artist, "t1 insane").len(), 1);
        assert_eq!(lib.sets(SortBy::Artist, "does not exist").len(), 0);
        // dropping a single .osu imports the whole folder
        let rep4 = import_path(&root.join("101 B - Two").join("a.osu"), &songs, &Known::default());
        assert_eq!(rep4.added.len(), 2);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn corrupt_index_is_set_aside() {
        let d = temp_dir("idx");
        fs::write(d.join("library.json"), b"[{broken").unwrap();
        let lib = Library::load(&d);
        assert!(lib.maps.is_empty());
        assert!(d.join("library.json.bad").exists());
        let _ = fs::remove_dir_all(d);
    }
}
