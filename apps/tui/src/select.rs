//! A selection's moves through a list, as the screens make them: `down` and
//! `up` stop at the ends, `next` and `previous` wrap around.

/// One down a list of `len`, staying on its last.
pub(crate) fn down(at: usize, len: usize) -> usize {
    (at + 1).min(len.saturating_sub(1))
}

/// One down a list of `len`, which has some, the last going to the first.
pub(crate) fn next(at: usize, len: usize) -> usize {
    (at + 1) % len
}

/// One up a list of `len`, which has some, the first going to the last.
pub(crate) fn previous(at: usize, len: usize) -> usize {
    (at + len - 1) % len
}

/// `at` in a list of `len`: its last when past it, the first when empty.
pub(crate) fn within(at: usize, len: usize) -> usize {
    at.min(len.saturating_sub(1))
}

/// `by` along a list of `len`, staying inside it.
pub(crate) fn step(at: usize, by: isize, len: usize) -> usize {
    (at as isize + by).clamp(0, (len as isize - 1).max(0)) as usize
}

/// `by` along a list of `len`, which has some, wrapping at either end.
pub(crate) fn turn(at: usize, by: isize, len: usize) -> usize {
    (at as isize + by).rem_euclid(len as isize) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_stop_or_wrap_at_the_ends() {
        assert_eq!((down(0, 3), down(2, 3), down(0, 0)), (1, 2, 0));
        assert_eq!((next(2, 3), previous(0, 3), previous(2, 3)), (0, 2, 1));
        assert_eq!((within(5, 3), within(1, 3), within(4, 0)), (2, 1, 0));
        assert_eq!((step(0, -1, 3), step(1, 5, 3), step(2, 1, 0)), (0, 2, 0));
        assert_eq!((turn(0, -1, 3), turn(2, 1, 3), turn(1, -4, 3)), (2, 0, 0));
    }
}
