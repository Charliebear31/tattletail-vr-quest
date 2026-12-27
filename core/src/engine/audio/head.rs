//! VR headphone cues on top of the level panning: the ear away from a sound hears it a little later and
//! duller (the head is in the way), and sounds from behind are slightly muffled.

/// Longest delay between the ears (a head is about 0.66 ms across), and the ring holding it.
const MAX_DELAY_S: f32 = 0.00066;
const RING: usize = 64;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Cues {
    /// Delay of the left and right ear, in output frames.
    pub delay: [f32; 2],
    /// One-pole low-pass of each ear: 1 = open, smaller = duller.
    pub open: [f32; 2],
}

fn coefficient(cutoff: f32, rate: f32) -> f32 { 1.0 - (-core::f32::consts::TAU * cutoff / rate).exp() }

/// `side`: -1 hard left .. 1 hard right. `front`: 1 ahead .. -1 behind. `amount`: the source's spatial blend.
pub fn cues(side: f32, front: f32, amount: f32, rate: f32) -> Cues {
    let (side, amount) = (side.clamp(-1.0, 1.0), amount.clamp(0.0, 1.0));
    let behind = (-front).clamp(0.0, 1.0) * amount;
    let mut c = Cues::default();
    // Ear 0 is the left one; it is in the shadow when the sound is on the right.
    for (ear, away) in [side.max(0.0) * amount, (-side).max(0.0) * amount].into_iter().enumerate() {
        c.delay[ear] = (away * MAX_DELAY_S * rate).min((RING - 2) as f32);
        // Cutoff falls from fully open towards 3 kHz in the shadow and 7 kHz behind.
        let cutoff = 20000.0 * (3000.0f32 / 20000.0).powf(away) * (7000.0f32 / 20000.0).powf(behind);
        c.open[ear] = if away == 0.0 && behind == 0.0 { 1.0 } else { coefficient(cutoff, rate) };
    }
    c
}

/// One source's memory between blocks.
pub struct Head {
    ring: [[f32; RING]; 2],
    at: usize,
    lp: [f32; 2],
    now: Option<Cues>,
}

impl Default for Head {
    fn default() -> Self { Head { ring: [[0.0; RING]; 2], at: 0, lp: [0.0; 2], now: None } }
}

impl Head {
    pub fn reset(&mut self) { *self = Head::default(); }

    /// Filter an interleaved stereo block, gliding from the last block's cues to `to` (no clicks).
    pub fn process(&mut self, to: Cues, buf: &mut [f32]) {
        let n = buf.len() / 2;
        if n == 0 { return; }
        let from = self.now.unwrap_or(to);
        for f in 0..n {
            let t = (f + 1) as f32 / n as f32;
            for ear in 0..2 {
                self.ring[ear][self.at] = buf[f * 2 + ear];
                let delay = from.delay[ear] + (to.delay[ear] - from.delay[ear]) * t;
                let (whole, part) = (delay as usize, delay.fract());
                let a = self.ring[ear][(self.at + RING - whole) % RING];
                let b = self.ring[ear][(self.at + RING - whole - 1) % RING];
                let x = a + (b - a) * part;
                let open = from.open[ear] + (to.open[ear] - from.open[ear]) * t;
                self.lp[ear] += (x - self.lp[ear]) * open;
                buf[f * 2 + ear] = self.lp[ear];
            }
            self.at = (self.at + 1) % RING;
        }
        self.now = Some(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(c: Cues) -> Vec<f32> {
        let mut h = Head::default();
        let mut buf = vec![0.0; 256];
        buf[0] = 1.0;
        buf[1] = 1.0;
        h.process(c, &mut buf);
        buf
    }
    fn first(buf: &[f32], ear: usize) -> usize { (0..buf.len() / 2).find(|f| buf[f * 2 + ear].abs() > 1e-6).unwrap() }
    fn peak(buf: &[f32], ear: usize) -> f32 { (0..buf.len() / 2).fold(0.0, |m, f| m.max(buf[f * 2 + ear].abs())) }

    #[test]
    fn ahead_is_untouched() {
        let b = click(cues(0.0, 1.0, 1.0, 48000.0));
        assert_eq!((b[0], b[1]), (1.0, 1.0));
        assert!(b[2..].iter().all(|v| *v == 0.0));
    }
    #[test]
    fn right_reaches_the_right_ear_first_and_clearer() {
        let b = click(cues(1.0, 0.0, 1.0, 48000.0));
        assert_eq!(first(&b, 1), 0);
        assert!((31..=33).contains(&first(&b, 0)), "left starts at {}", first(&b, 0));
        assert!(peak(&b, 0) < peak(&b, 1) * 0.6);
    }
    #[test]
    fn behind_is_duller_than_ahead() {
        assert!(peak(&click(cues(0.0, -1.0, 1.0, 48000.0)), 0) < 0.75);
    }
    #[test]
    fn flat_sounds_are_left_alone() {
        assert_eq!(cues(1.0, -1.0, 0.0, 48000.0), cues(0.0, 1.0, 1.0, 48000.0));
    }
}
