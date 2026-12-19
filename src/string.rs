//! This module contains the parallel iterator types for owned strings
//! (`String`). You will rarely need to interact with it directly
//! unless you have need to name one of the iterator types.

use crate::iter::plumbing::*;
use crate::math::simplify_range;
use crate::prelude::*;
use std::ops::{Range, RangeBounds};

impl<'a> ParallelDrainRange<usize> for &'a mut String {
    type Iter = Drain<'a>;
    type Item = char;

    fn par_drain<R: RangeBounds<usize>>(self, range: R) -> Self::Iter {
        let range = simplify_range(range, self.len());
        assert!(self.is_char_boundary(range.start));
        assert!(self.is_char_boundary(range.end));
        Drain {
            range,
            string: self,
        }
    }
}

/// Draining parallel iterator that moves a range of characters out of a string,
/// but keeps the total capacity.
#[derive(Debug)]
pub struct Drain<'a> {
    string: &'a mut String,
    range: Range<usize>,
}

impl<'a> ParallelIterator for Drain<'a> {
    type Item = char;

    fn drive_unindexed<C>(self, consumer: C) -> C::Result
    where
        C: UnindexedConsumer<Self::Item>,
    {
        self.string[self.range.clone()]
            .par_chars()
            .drive_unindexed(consumer)
    }
}

impl<'a> Drop for Drain<'a> {
    fn drop(&mut self) {
        // Remove the drained range.
        self.string.drain(self.range.clone());
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn par_drain_non_char_boundary_panics_immediately() {
        let mut s = String::from("🦀");

        let invalid_ranges: [Range<usize>; 4] = [1..4, 0..3, 1..3, 1..1];
        for range in invalid_ranges {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let drain = s.par_drain(range.clone());
                std::mem::forget(drain);
            }));
            assert!(
                result.is_err(),
                "par_drain({range:?}) should panic immediately on non-char boundary"
            );
            assert_eq!(s, "🦀");
        }

        let result = catch_unwind(AssertUnwindSafe(|| {
            let drain = s.par_drain(..=0);
            std::mem::forget(drain);
        }));
        assert!(
            result.is_err(),
            "par_drain(..=0) should panic immediately on non-char boundary"
        );
        assert_eq!(s, "🦀");
    }

    #[test]
    fn par_drain_non_char_boundary_driven_does_not_abort() {
        let mut s = String::from("a🦀b");

        let invalid_ranges: [Range<usize>; 4] = [2..5, 1..4, 2..4, 2..2];
        for range in invalid_ranges {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let _: String = s.par_drain(range.clone()).collect();
            }));
            assert!(
                result.is_err(),
                "par_drain({range:?}).collect() should panic cleanly"
            );
            assert_eq!(s, "a🦀b");
        }
    }

    #[test]
    fn par_drain_multibyte_valid() {
        let mut s = String::from("a🦀b🚀c");
        let drained: String = s.par_drain(1..1 + '🦀'.len_utf8()).collect();
        assert_eq!(drained, "🦀");
        assert_eq!(s, "ab🚀c");

        let start = 2;
        let end = start + '🚀'.len_utf8();
        drop(s.par_drain(start..end));
        assert_eq!(s, "abc");
    }
}
