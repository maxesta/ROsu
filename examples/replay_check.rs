//! Debug helper: re-plays an exported `.osr` through the game engine headlessly and compares the result
//! with the counts stored in the replay header (a check that the exported input really reproduces the play).
//!
//! usage: cargo run --release --example replay_check -- <replay.osr> <beatmap.osu>
use lzma_rust2::LzmaReader;
use osu_offline::beatmap::{Beatmap, Vec2};
use osu_offline::play::*;
use osu_offline::replay;
use std::io::Read;
use std::sync::Arc;

struct Rd<'a>(&'a [u8], usize);
impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.0[self.1..self.1 + n];
        self.1 += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn string(&mut self) -> String {
        if self.u8() == 0 {
            return String::new();
        }
        let (mut n, mut shift) = (0usize, 0);
        loop {
            let b = self.u8();
            n |= ((b & 0x7f) as usize) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                break;
            }
        }
        String::from_utf8_lossy(self.take(n)).into_owned()
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let osr = std::fs::read(args.next().expect("usage: replay_check <replay.osr> <beatmap.osu>")).unwrap();
    let bm = Beatmap::parse_bytes(&std::fs::read(args.next().expect("beatmap.osu")).unwrap()).unwrap();

    let mut r = Rd(&osr, 0);
    let _mode = r.u8();
    let _version = r.i32();
    let _md5 = r.string();
    let player = r.string();
    let _replay_md5 = r.string();
    let want: Vec<u32> = (0..6).map(|_| r.u16() as u32).collect();
    let score = r.i32();
    let combo = r.u16();
    let _perfect = r.u8();
    let mods_bits = r.i32() as u32;
    let _life = r.string();
    r.take(8);
    let n = r.i32() as usize;
    let mut text = String::new();
    LzmaReader::new_mem_limit(r.take(n), u32::MAX, None).unwrap().read_to_string(&mut text).unwrap();

    let pm = Arc::new(PlayMap::new(&bm, mods_bits));
    let flip = mods_bits & mods::HR != 0;
    let mut game = Game::new(pm.clone());
    let (mut t, mut down) = (0i64, [false; 4]);
    let frames = replay::parse_text(&text, flip);
    for f in &frames {
        t = f.t as i64;
        let k = f.keys;
        game.cursor_move(t as f64, Vec2::new(f.x, f.y));
        let now = [k & 4 != 0, k & 8 != 0, k & 1 != 0 && k & 4 == 0, k & 2 != 0 && k & 8 == 0];
        for i in 0..4 {
            if now[i] && !down[i] {
                game.key_press(t as f64, i as u8);
            } else if !now[i] && down[i] {
                game.key_release(t as f64, i as u8);
            }
        }
        down = now;
    }
    let mut tt = t as f64;
    while !game.finished() && tt < pm.last_time + 3000.0 {
        tt += 16.0;
        game.advance(tt);
    }
    let s = &game.stats;
    println!("player {player}, {} frames, mods {mods_bits}", frames.len());
    println!("header:  n300 {} n100 {} n50 {} miss {} score {score} combo {combo}", want[0], want[1], want[2], want[5]);
    println!("re-play: n300 {} n100 {} n50 {} miss {} score {} combo {}", s.n300, s.n100, s.n50, s.miss, s.score.round(), s.max_combo);
    let same = [s.n300, s.n100, s.n50, s.miss] == [want[0], want[1], want[2], want[5]]
        && s.score.round() as i32 == score
        && s.max_combo == combo as u32;
    println!("{}", if same { "OK: the replay reproduces the score" } else { "MISMATCH" });
    if !same {
        std::process::exit(1);
    }
}
