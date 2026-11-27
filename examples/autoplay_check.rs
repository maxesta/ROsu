//! Debug helper: runs the autoplay bot over a .osu file headlessly and prints every non-perfect result.
use osu_offline::beatmap::Beatmap;
use osu_offline::play::*;
use std::sync::Arc;

fn main() {
    let path = std::env::args().nth(1).expect("usage: autoplay_check <file.osu> [mods]");
    let m: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(0) | mods::AUTO;
    let bytes = std::fs::read(&path).unwrap();
    let bm = Beatmap::parse_bytes(&bytes).unwrap();
    let pm = Arc::new(PlayMap::new(&bm, m));
    let mut game = Game::new(pm.clone());
    let mut auto = Autoplay::new(&pm);
    let mut t = pm.start_time;
    let end = pm.last_time + 2000.0;
    let frame = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(16.0f64);
    while t < end {
        t += frame;
        auto.drive(&mut game, t);
        for ev in game.events.drain(..) {
            match ev {
                GameEvent::Hit { obj, judge, time, .. } if judge != Judge::Great => {
                    println!("obj {obj} (t={}) judged {:?} at {time:.1}", pm.objs[obj].time, judge)
                }
                GameEvent::SliderBreak { time, pos } => println!("slider break at {time:.1} pos ({:.0},{:.0})", pos.x, pos.y),
                GameEvent::ComboBreak { .. } => println!("combo break"),
                _ => {}
            }
        }
        if game.finished() {
            break;
        }
    }
    let s = &game.stats;
    println!(
        "score {} acc {:.2}% combo {}/{} n300 {} n100 {} n50 {} miss {}",
        s.score,
        s.accuracy() * 100.0,
        s.max_combo,
        pm.max_combo,
        s.n300,
        s.n100,
        s.n50,
        s.miss
    );
}
