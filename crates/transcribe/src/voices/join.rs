//! Joins the groups found in each block of audio into the voices of the
//! track, by their fingerprints. No model here.

/// Two groups this alike (cosine) are the same person. Measured with the
/// WeSpeaker model on long extracts: 0.8 to 0.95 for one person, under 0.5
/// for two (decisions.md section 27).
pub const SAME: f32 = 0.55;
/// A fingerprint taken from less speech than this part of [`least`] says little:
/// the group does not count when voices are told apart.
pub const SHORT: f32 = 0.5;
/// Someone who speaks less than this in all is not shown as one more
/// person: too often it is a laugh, a noise or two people at once.
const LEAST: f32 = 8.0;
/// In a short recording: this part of the speech, but 3 s at least.
const PART: f32 = 0.1;

fn least(speech: f32) -> f32 {
    (speech * PART).clamp(3.0, LEAST)
}

/// What one person said in one block, as far as the model can tell.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Seconds of speech.
    pub seconds: f32,
    /// Fingerprint, of length 1.
    pub print: Vec<f32>,
}

pub fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The voice of each group, numbered from 0 in no special order.
pub fn join(groups: &[Group]) -> Vec<usize> {
    struct Voice {
        members: Vec<usize>,
        seconds: f32,
        sum: Vec<f32>,
        print: Vec<f32>,
    }
    let least = least(groups.iter().map(|g| g.seconds).sum());
    let mut voices: Vec<Voice> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.seconds >= least * SHORT)
        .map(|(i, g)| Voice {
            members: vec![i],
            seconds: g.seconds,
            sum: g.print.iter().map(|x| x * g.seconds).collect(),
            print: g.print.clone(),
        })
        .collect();
    // the most alike pair first
    loop {
        let mut best = (SAME, 0, 0);
        for i in 0..voices.len() {
            for j in i + 1..voices.len() {
                let a = alike(&voices[i].print, &voices[j].print);
                if a >= best.0 {
                    best = (a, i, j);
                }
            }
        }
        if best.2 == 0 {
            break;
        }
        let b = voices.remove(best.2);
        let a = &mut voices[best.1];
        a.members.extend(b.members);
        a.seconds += b.seconds;
        a.sum.iter_mut().zip(&b.sum).for_each(|(x, y)| *x += y);
        a.print = unit(a.sum.clone());
    }
    voices.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    let n = voices.iter().filter(|v| v.seconds >= least).count().max(1);
    voices.truncate(n);
    let mut out = vec![0; groups.len()];
    for (g, to) in groups.iter().zip(&mut out) {
        let near = |v: &Voice| alike(&g.print, &v.print);
        *to = (0..voices.len()).max_by(|&a, &b| near(&voices[a]).total_cmp(&near(&voices[b]))).unwrap_or(0);
    }
    // a member stays where it was joined
    for (v, x) in voices.iter().enumerate() {
        x.members.iter().for_each(|&i| out[i] = v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fingerprint at `deg` degrees on a circle.
    fn g(seconds: f32, deg: f32) -> Group {
        Group { seconds, print: vec![deg.to_radians().cos(), deg.to_radians().sin()] }
    }

    #[test]
    fn groups_of_one_person_are_joined_across_blocks() {
        let v = join(&[g(60.0, 0.0), g(30.0, 90.0), g(50.0, 10.0), g(20.0, 80.0)]);
        assert_eq!(v[0], v[2]);
        assert_eq!(v[1], v[3]);
        assert_ne!(v[0], v[1]);
    }

    #[test]
    fn a_short_group_adds_no_one() {
        // 3 s and unlike the others: goes to the nearest voice
        let v = join(&[g(100.0, 0.0), g(30.0, 90.0), g(3.0, 100.0)]);
        assert_eq!(v[2], v[1]);
        // three short groups alike do not make a person either
        let v = join(&[g(100.0, 0.0), g(3.0, 90.0), g(3.0, 90.0), g(3.0, 90.0)]);
        assert_eq!(v, [0, 0, 0, 0]);
        // from 4 s they do, once there are 8 s in all
        let v = join(&[g(100.0, 0.0), g(4.0, 90.0), g(4.0, 90.0)]);
        assert_eq!(v, [0, 1, 1]);
        let v = join(&[g(100.0, 0.0), g(7.0, 90.0)]);
        assert_eq!(v, [0, 0]);
    }

    #[test]
    fn a_long_print_weighs_more_than_a_short_one() {
        // the first two join (0.64 alike); the third is 0.5 like the long one
        // and 0.6 like the short one: 0.51 like both, 0.61 if they counted
        // the same
        let p = |seconds, x: [f32; 3]| Group { seconds, print: unit(x.into()) };
        let three = [p(100.0, [1.0, 0.0, 0.0]), p(5.0, [0.643, 0.766, 0.0]), p(20.0, [0.5, 0.364, 0.786])];
        let v = join(&three);
        assert_eq!(v, [0, 0, 1]);
        let v = join(&[g(100.0, 0.0), g(20.0, 50.0), g(30.0, 66.0)]);
        assert_eq!(v, [0, 1, 1], "the most alike pair first");
    }

    #[test]
    fn nothing_or_only_short_groups() {
        assert_eq!(join(&[]), Vec::<usize>::new());
        assert_eq!(join(&[g(1.0, 0.0), g(2.0, 90.0)]), [0, 0]);
        assert_eq!(join(&[g(2.0, 0.0), g(2.5, 90.0)]), [0, 0], "never under 3 s");
        assert_eq!(join(&[g(5.0, 0.0), g(6.0, 90.0)]), [1, 0], "but a short recording can have two people");
    }

    #[test]
    fn a_unit_print_has_length_one() {
        assert_eq!(unit(vec![3.0, 4.0]), [0.6, 0.8]);
        assert_eq!(unit(vec![0.0, 0.0]), [0.0, 0.0]);
    }
}
