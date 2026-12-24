use super::*;
use std::cell::Cell;
use std::iter::{self, Fuse};

/// `Intersperse` is an iterator that inserts a particular item between each
/// item of the adapted iterator.  This struct is created by the
/// [`intersperse()`] method on [`ParallelIterator`]
///
/// [`intersperse()`]: ParallelIterator::intersperse()
#[must_use = "iterator adaptors are lazy and do nothing unless consumed"]
#[derive(Clone, Debug)]
pub struct Intersperse<I>
where
    I: ParallelIterator,
{
    base: I,
    item: I::Item,
}

impl<I> Intersperse<I>
where
    I: ParallelIterator<Item: Clone>,
{
    /// Creates a new `Intersperse` iterator
    pub(super) fn new(base: I, item: I::Item) -> Self {
        Intersperse { base, item }
    }
}

impl<I> ParallelIterator for Intersperse<I>
where
    I: ParallelIterator<Item: Clone>,
{
    type Item = I::Item;

    fn drive_unindexed<C>(self, consumer: C) -> C::Result
    where
        C: UnindexedConsumer<I::Item>,
    {
        if self.base.opt_len().is_some() {
            // The base length is known exactly, so it will only split the
            // consumer at exact item counts, and `clone_first` is accurate.
            let consumer1 = IntersperseConsumer::new(consumer, self.item);
            self.base.drive_unindexed(consumer1)
        } else {
            // With a truly unindexed base, a split-off left part may produce
            // no items at all (e.g. `filter` removing everything on the
            // left), so we cannot know in advance whether the right part
            // should start with a cloned item. Use a consumer that defers
            // each separator between split parts until the reducer knows
            // whether both sides produced anything.
            let consumer1 = IntersperseUnindexedConsumer::new(consumer, self.item);
            self.base.drive_unindexed(consumer1).part
        }
    }

    fn opt_len(&self) -> Option<usize> {
        match self.base.opt_len()? {
            0 => Some(0),
            len => len.checked_add(len - 1),
        }
    }
}

impl<I> IndexedParallelIterator for Intersperse<I>
where
    I: IndexedParallelIterator<Item: Clone>,
{
    fn drive<C>(self, consumer: C) -> C::Result
    where
        C: Consumer<Self::Item>,
    {
        let consumer1 = IntersperseConsumer::new(consumer, self.item);
        self.base.drive(consumer1)
    }

    fn len(&self) -> usize {
        let len = self.base.len();
        if len > 0 {
            len.checked_add(len - 1).expect("overflow")
        } else {
            0
        }
    }

    fn with_producer<CB>(self, callback: CB) -> CB::Output
    where
        CB: ProducerCallback<Self::Item>,
    {
        let len = self.len();
        return self.base.with_producer(Callback {
            callback,
            item: self.item,
            len,
        });

        struct Callback<CB, T> {
            callback: CB,
            item: T,
            len: usize,
        }

        impl<T, CB> ProducerCallback<T> for Callback<CB, T>
        where
            CB: ProducerCallback<T>,
            T: Clone + Send,
        {
            type Output = CB::Output;

            fn callback<P>(self, base: P) -> CB::Output
            where
                P: Producer<Item = T>,
            {
                let producer = IntersperseProducer::new(base, self.item, self.len);
                self.callback.callback(producer)
            }
        }
    }
}

struct IntersperseProducer<P>
where
    P: Producer,
{
    base: P,
    item: P::Item,
    len: usize,
    clone_first: bool,
}

impl<P> IntersperseProducer<P>
where
    P: Producer,
{
    fn new(base: P, item: P::Item, len: usize) -> Self {
        IntersperseProducer {
            base,
            item,
            len,
            clone_first: false,
        }
    }
}

impl<P> Producer for IntersperseProducer<P>
where
    P: Producer<Item: Clone + Send>,
{
    type Item = P::Item;
    type IntoIter = IntersperseIter<P::IntoIter>;

    fn into_iter(self) -> Self::IntoIter {
        IntersperseIter {
            base: self.base.into_iter().fuse(),
            item: self.item,
            clone_first: self.len > 0 && self.clone_first,

            // If there's more than one item, then even lengths end the opposite
            // of how they started with respect to interspersed clones.
            clone_last: self.len > 1 && ((self.len & 1 == 0) ^ self.clone_first),
        }
    }

    fn min_len(&self) -> usize {
        self.base.min_len()
    }
    fn max_len(&self) -> usize {
        self.base.max_len()
    }

    fn split_at(self, index: usize) -> (Self, Self) {
        debug_assert!(index <= self.len);

        // The left needs half of the items from the base producer, and the
        // other half will be our interspersed item.  If we're not leading with
        // a cloned item, then we need to round up the base number of items,
        // otherwise round down.
        let base_index = (index + !self.clone_first as usize) / 2;
        let (left_base, right_base) = self.base.split_at(base_index);

        let left = IntersperseProducer {
            base: left_base,
            item: self.item.clone(),
            len: index,
            clone_first: self.clone_first,
        };

        let right = IntersperseProducer {
            base: right_base,
            item: self.item,
            len: self.len - index,

            // If the index is odd, the right side toggles `clone_first`.
            clone_first: (index & 1 == 1) ^ self.clone_first,
        };

        (left, right)
    }

    fn fold_with<F>(self, folder: F) -> F
    where
        F: Folder<Self::Item>,
    {
        let folder1 = IntersperseFolder {
            base: folder,
            item: self.item,
            clone_first: self.clone_first,
        };
        self.base.fold_with(folder1).base
    }
}

struct IntersperseIter<I>
where
    I: Iterator,
{
    base: Fuse<I>,
    item: I::Item,
    clone_first: bool,
    clone_last: bool,
}

impl<I> Iterator for IntersperseIter<I>
where
    I: DoubleEndedIterator<Item: Clone> + ExactSizeIterator,
{
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        if self.clone_first {
            self.clone_first = false;
            Some(self.item.clone())
        } else if let next @ Some(_) = self.base.next() {
            // If there are any items left, we'll need another clone in front.
            self.clone_first = self.base.len() != 0;
            next
        } else if self.clone_last {
            self.clone_last = false;
            Some(self.item.clone())
        } else {
            None
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl<I> DoubleEndedIterator for IntersperseIter<I>
where
    I: DoubleEndedIterator<Item: Clone> + ExactSizeIterator,
{
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.clone_last {
            self.clone_last = false;
            Some(self.item.clone())
        } else if let next_back @ Some(_) = self.base.next_back() {
            // If there are any items left, we'll need another clone in back.
            self.clone_last = self.base.len() != 0;
            next_back
        } else if self.clone_first {
            self.clone_first = false;
            Some(self.item.clone())
        } else {
            None
        }
    }
}

impl<I> ExactSizeIterator for IntersperseIter<I>
where
    I: DoubleEndedIterator<Item: Clone> + ExactSizeIterator,
{
    fn len(&self) -> usize {
        let len = self.base.len();
        len + len.saturating_sub(1) + self.clone_first as usize + self.clone_last as usize
    }
}

struct IntersperseConsumer<C, T> {
    base: C,
    item: T,
    clone_first: Cell<bool>,
}

impl<C, T> IntersperseConsumer<C, T>
where
    C: Consumer<T>,
{
    fn new(base: C, item: T) -> Self {
        IntersperseConsumer {
            base,
            item,
            clone_first: false.into(),
        }
    }
}

impl<C, T> Consumer<T> for IntersperseConsumer<C, T>
where
    C: Consumer<T>,
    T: Clone + Send,
{
    type Folder = IntersperseFolder<C::Folder, T>;
    type Reducer = C::Reducer;
    type Result = C::Result;

    fn split_at(mut self, index: usize) -> (Self, Self, Self::Reducer) {
        // We'll feed twice as many items to the base consumer, except if we're
        // not currently leading with a cloned item, then it's one less.
        let base_index = index + index.saturating_sub(!self.clone_first.get() as usize);
        let (left, right, reducer) = self.base.split_at(base_index);

        let right = IntersperseConsumer {
            base: right,
            item: self.item.clone(),
            // If the left part gets no items, the right part is still first.
            clone_first: (index > 0 || self.clone_first.get()).into(),
        };
        self.base = left;
        (self, right, reducer)
    }

    fn into_folder(self) -> Self::Folder {
        IntersperseFolder {
            base: self.base.into_folder(),
            item: self.item,
            clone_first: self.clone_first.get(),
        }
    }

    fn full(&self) -> bool {
        self.base.full()
    }
}

impl<C, T> UnindexedConsumer<T> for IntersperseConsumer<C, T>
where
    C: UnindexedConsumer<T>,
    T: Clone + Send,
{
    fn split_off_left(&self) -> Self {
        let left = IntersperseConsumer {
            base: self.base.split_off_left(),
            item: self.item.clone(),
            clone_first: self.clone_first.clone(),
        };
        self.clone_first.set(true);
        left
    }

    fn to_reducer(&self) -> Self::Reducer {
        self.base.to_reducer()
    }
}

struct IntersperseFolder<C, T> {
    base: C,
    item: T,
    clone_first: bool,
}

impl<C, T> Folder<T> for IntersperseFolder<C, T>
where
    C: Folder<T>,
    T: Clone,
{
    type Result = C::Result;

    fn consume(mut self, item: T) -> Self {
        if self.clone_first {
            self.base = self.base.consume(self.item.clone());
            if self.base.full() {
                return self;
            }
        } else {
            self.clone_first = true;
        }
        self.base = self.base.consume(item);
        self
    }

    fn consume_iter<I>(self, iter: I) -> Self
    where
        I: IntoIterator<Item = T>,
    {
        let mut clone_first = self.clone_first;
        let between_item = self.item;
        let base = self.base.consume_iter(iter.into_iter().flat_map(|item| {
            let first = if clone_first {
                Some(between_item.clone())
            } else {
                clone_first = true;
                None
            };
            first.into_iter().chain(iter::once(item))
        }));
        IntersperseFolder {
            base,
            item: between_item,
            clone_first,
        }
    }

    fn complete(self) -> C::Result {
        self.base.complete()
    }

    fn full(&self) -> bool {
        self.base.full()
    }
}

/// Consumer for a truly unindexed base iterator.
///
/// Each split reserves a separate base consumer for the separator between
/// the left and right parts, stored as the left part's `trailing_sep`. The
/// separator is only fed to that consumer by the reducer, and only if both
/// sides produced at least one item, so an empty left part (e.g. everything
/// filtered out) does not leave a leading separator, and a discarded
/// separator has no side effects on the base consumer.
struct IntersperseUnindexedConsumer<C, T> {
    base: C,
    item: T,
    trailing_sep: Option<(C, T)>,
}

impl<C, T> IntersperseUnindexedConsumer<C, T> {
    fn new(base: C, item: T) -> Self {
        IntersperseUnindexedConsumer {
            base,
            item,
            trailing_sep: None,
        }
    }
}

struct IntersperseUnindexedResult<C, T>
where
    C: Consumer<T>,
{
    started: bool,
    part: C::Result,
    trailing_sep: Option<(C, T)>,
}

struct IntersperseUnindexedReducer<C, T>
where
    C: Consumer<T>,
{
    // Two reducers, so the left part, separator, and right part can all be
    // combined in one `reduce` call.
    base: C::Reducer,
    extra: C::Reducer,
    marker: std::marker::PhantomData<fn(T)>,
}

impl<C, T> Consumer<T> for IntersperseUnindexedConsumer<C, T>
where
    C: UnindexedConsumer<T>,
    T: Clone + Send,
{
    type Folder = IntersperseUnindexedFolder<C, T>;
    type Reducer = IntersperseUnindexedReducer<C, T>;
    type Result = IntersperseUnindexedResult<C, T>;

    fn split_at(self, index: usize) -> (Self, Self, Self::Reducer) {
        // The left part is fed `index` items, plus the separators between
        // them, and the separator after it gets its own base consumer.
        let left_len = index.saturating_mul(2).saturating_sub(1);
        let (left_base, rest, base_reducer) = self.base.split_at(left_len);
        let (sep_base, right_base, extra_reducer) = rest.split_at(1);

        let left = IntersperseUnindexedConsumer {
            base: left_base,
            item: self.item.clone(),
            trailing_sep: Some((sep_base, self.item.clone())),
        };
        let right = IntersperseUnindexedConsumer {
            base: right_base,
            item: self.item,
            trailing_sep: self.trailing_sep,
        };
        let reducer = IntersperseUnindexedReducer {
            base: base_reducer,
            extra: extra_reducer,
            marker: std::marker::PhantomData,
        };
        (left, right, reducer)
    }

    fn into_folder(self) -> Self::Folder {
        IntersperseUnindexedFolder {
            base: self.base.into_folder(),
            item: self.item,
            started: false,
            trailing_sep: self.trailing_sep,
        }
    }

    fn full(&self) -> bool {
        self.base.full()
    }
}

impl<C, T> UnindexedConsumer<T> for IntersperseUnindexedConsumer<C, T>
where
    C: UnindexedConsumer<T>,
    T: Clone + Send,
{
    fn split_off_left(&self) -> Self {
        let left_base = self.base.split_off_left();
        let sep_base = self.base.split_off_left();
        IntersperseUnindexedConsumer {
            base: left_base,
            item: self.item.clone(),
            trailing_sep: Some((sep_base, self.item.clone())),
        }
    }

    fn to_reducer(&self) -> Self::Reducer {
        IntersperseUnindexedReducer {
            base: self.base.to_reducer(),
            extra: self.base.to_reducer(),
            marker: std::marker::PhantomData,
        }
    }
}

struct IntersperseUnindexedFolder<C, T>
where
    C: Consumer<T>,
{
    base: C::Folder,
    item: T,
    started: bool,
    trailing_sep: Option<(C, T)>,
}

impl<C, T> Folder<T> for IntersperseUnindexedFolder<C, T>
where
    C: Consumer<T>,
    T: Clone,
{
    type Result = IntersperseUnindexedResult<C, T>;

    fn consume(mut self, item: T) -> Self {
        if self.started {
            self.base = self.base.consume(self.item.clone());
            if self.base.full() {
                return self;
            }
        } else {
            self.started = true;
        }
        self.base = self.base.consume(item);
        self
    }

    fn consume_iter<I>(self, iter: I) -> Self
    where
        I: IntoIterator<Item = T>,
    {
        let mut started = self.started;
        let between_item = self.item;
        let base = self.base.consume_iter(iter.into_iter().flat_map(|item| {
            let first = if started {
                Some(between_item.clone())
            } else {
                started = true;
                None
            };
            first.into_iter().chain(iter::once(item))
        }));
        IntersperseUnindexedFolder {
            base,
            item: between_item,
            started,
            trailing_sep: self.trailing_sep,
        }
    }

    fn complete(self) -> Self::Result {
        IntersperseUnindexedResult {
            started: self.started,
            part: self.base.complete(),
            trailing_sep: self.trailing_sep,
        }
    }

    fn full(&self) -> bool {
        self.base.full()
    }
}

impl<C, T> Reducer<IntersperseUnindexedResult<C, T>> for IntersperseUnindexedReducer<C, T>
where
    C: Consumer<T>,
{
    fn reduce(
        self,
        left: IntersperseUnindexedResult<C, T>,
        right: IntersperseUnindexedResult<C, T>,
    ) -> IntersperseUnindexedResult<C, T> {
        let started = left.started || right.started;
        let part = if left.started && right.started {
            match left.trailing_sep {
                Some((sep_consumer, sep_item)) => {
                    let sep_part = sep_consumer.into_folder().consume(sep_item).complete();
                    let part = self.base.reduce(left.part, sep_part);
                    self.extra.reduce(part, right.part)
                }
                None => {
                    debug_assert!(false, "missing separator consumer between split parts");
                    self.base.reduce(left.part, right.part)
                }
            }
        } else {
            // One side produced nothing, so the separator between them is
            // dropped without ever feeding it to its consumer.
            self.base.reduce(left.part, right.part)
        };
        IntersperseUnindexedResult {
            started,
            part,
            trailing_sep: right.trailing_sep,
        }
    }
}
