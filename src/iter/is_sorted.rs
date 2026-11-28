use std::sync::atomic::{AtomicBool, Ordering};

use super::{Consumer, Folder, ParallelIterator, Reducer, UnindexedConsumer};

#[inline]
pub(super) fn is_sorted<I>(
    par_iter: I,
    compare_op: impl Fn(&I::Item, &I::Item) -> bool + Sync,
) -> bool
where
    I: ParallelIterator,
{
    let shared_state = SharedState {
        sorted: AtomicBool::new(true),
        compare_op,
    };

    par_iter.drive_unindexed(&shared_state);
    shared_state.sorted.into_inner()
}

struct SharedState<F> {
    sorted: AtomicBool,
    compare_op: F,
}

struct IsSortedFolder<'a, T, F> {
    shared_state: &'a SharedState<F>,
    state: FirstLast<T>,
}

enum FirstLast<T> {
    None,
    Some {
        first: T,
        // We keep the last item to compare to the first item of the right split.
        last: Option<T>,
    },
}

impl<'a, T, F> Consumer<T> for &'a SharedState<F>
where
    T: Send,
    F: Fn(&T, &T) -> bool + Sync,
{
    type Folder = IsSortedFolder<'a, T, F>;

    type Reducer = Self;

    type Result = FirstLast<T>;

    #[inline]
    fn split_at(self, _index: usize) -> (Self, Self, Self::Reducer) {
        (self, self, self)
    }

    #[inline]
    fn into_folder(self) -> Self::Folder {
        IsSortedFolder {
            shared_state: self,
            state: FirstLast::None,
        }
    }

    #[inline]
    fn full(&self) -> bool {
        not_sorted(&self.sorted)
    }
}

impl<T, F> UnindexedConsumer<T> for &SharedState<F>
where
    T: Send,
    F: Fn(&T, &T) -> bool + Sync,
{
    #[inline]
    fn split_off_left(&self) -> Self {
        self
    }

    #[inline]
    fn to_reducer(&self) -> Self::Reducer {
        self
    }
}

impl<T, F> Reducer<FirstLast<T>> for &SharedState<F>
where
    F: Fn(&T, &T) -> bool,
{
    #[inline]
    fn reduce(self, left: FirstLast<T>, right: FirstLast<T>) -> FirstLast<T> {
        match (left, right) {
            // The answer is straightforwards if either is `None`.
            (range, FirstLast::None) | (FirstLast::None, range) => range,

            // It's determined to not be sorted. Whatever returned isn't important.
            _ if not_sorted(&self.sorted) => FirstLast::None,

            (
                FirstLast::Some {
                    first: left_last,
                    last: None,
                }
                | FirstLast::Some {
                    last: Some(left_last),
                    ..
                },
                FirstLast::Some {
                    first: right_first, ..
                },
            ) if !(self.compare_op)(&left_last, &right_first) => {
                make_not_sorted(&self.sorted);
                // It's determined to not be sorted. Whatever returned isn't important.
                FirstLast::None
            }

            (
                FirstLast::Some { first, .. },
                FirstLast::Some {
                    first: last,
                    last: None,
                }
                | FirstLast::Some {
                    last: Some(last), ..
                },
            ) => FirstLast::Some {
                first,
                last: Some(last),
            },
        }
    }
}

impl<T, F> Folder<T> for IsSortedFolder<'_, T, F>
where
    F: Fn(&T, &T) -> bool,
{
    type Result = FirstLast<T>;

    #[inline]
    fn consume(mut self, item: T) -> Self {
        let FirstLast::Some { first, last } = &mut self.state else {
            self.state = FirstLast::Some {
                first: item,
                last: None,
            };
            return self;
        };

        let prev = last.as_ref().unwrap_or(first);
        if (self.shared_state.compare_op)(prev, &item) {
            *last = Some(item);
        } else {
            make_not_sorted(&self.shared_state.sorted);
        }

        self
    }

    #[inline]
    fn complete(self) -> Self::Result {
        self.state
    }

    #[inline]
    fn full(&self) -> bool {
        not_sorted(&self.shared_state.sorted)
    }

    #[inline]
    fn consume_iter<I>(mut self, iter: I) -> Self
    where
        I: IntoIterator<Item = T>,
    {
        let mut items = iter.into_iter();

        // We only loop twice at best.
        let (first, last) = loop {
            match &mut self.state {
                state @ FirstLast::None => {
                    let Some(item) = items.next() else {
                        return self;
                    };

                    *state = FirstLast::Some {
                        first: item,
                        last: None,
                    };

                    // We should try to stop as soon as possible
                    // after one item is pulled out.
                    if not_sorted(&self.shared_state.sorted) {
                        return self;
                    }
                }
                FirstLast::Some { first, last } => break (&*first, last),
            };
        };

        let prev = if let Some(last) = last {
            last
        } else {
            let Some(item) = items.next() else {
                return self;
            };

            if !(self.shared_state.compare_op)(first, &item) {
                make_not_sorted(&self.shared_state.sorted);
                return self;
            }

            // We should try to stop as soon as possible
            // after one item is pulled out.
            if not_sorted(&self.shared_state.sorted) {
                return self;
            }

            last.insert(item)
        };

        for item in items {
            if !(self.shared_state.compare_op)(prev, &item) {
                make_not_sorted(&self.shared_state.sorted);
                break;
            }

            if not_sorted(&self.shared_state.sorted) {
                break;
            }

            *prev = item;
        }

        self
    }
}

#[inline]
fn not_sorted(sorted: &AtomicBool) -> bool {
    !sorted.load(Ordering::Relaxed)
}

#[inline]
fn make_not_sorted(sorted: &AtomicBool) {
    sorted.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use crate::{iter::repeat_n, prelude::*};

    use super::is_sorted;

    // Empty parallel iterators are always sorted.
    #[test]
    fn no_element() {
        let is_sorted = is_sorted(crate::iter::empty::<i32>(), i32::le);
        assert!(is_sorted);
    }

    // 1-element parallel iterators are always sorted.
    #[test]
    fn one_element() {
        let is_sorted = is_sorted([1].into_par_iter(), i32::le);
        assert!(is_sorted);
    }

    #[test]
    fn very_small_chunks() {
        let par_iter = repeat_n(0, 8).with_min_len(0).with_max_len(1);
        let is_sorted = is_sorted(par_iter, i32::le);
        assert!(is_sorted);
    }

    #[test]
    fn two_element_chunks() {
        let par_iter = repeat_n(0, 8).with_min_len(1).with_max_len(2);
        let is_sorted = is_sorted(par_iter, i32::le);
        assert!(is_sorted);
    }

    #[test]
    fn bigger_chunks() {
        let par_iter = repeat_n(0, 20).with_min_len(3).with_max_len(5);
        let is_sorted = is_sorted(par_iter, i32::le);
        assert!(is_sorted);
    }

    #[test]
    fn not_sorted() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let par_iter = repeat_n(0, 20).with_min_len(3).with_max_len(5);

        // False after a number of comparisons are made.
        // (Should be less than the number of elements)
        let compare_count = AtomicUsize::new(0);
        let is_sorted = is_sorted(par_iter, move |_, _| {
            const MAX_COMPARE_COUNT: usize = 15;
            compare_count.fetch_add(1, Ordering::SeqCst) < MAX_COMPARE_COUNT
        });

        assert!(!is_sorted);
    }
}
