//! Defines the Row type which makes up lines in the grid.
//!
//! Arch Commander : une ligne peut être « rangée ». Ses cases (24 octets
//! chacune) laissent alors la place à une forme compacte, et reviennent
//! d'elles-mêmes au premier regard. Une ligne neuve n'a pas encore de cases.

use std::cell::OnceCell;
use std::cmp::{max, min};
use std::ops::{Index, IndexMut, Range, RangeFrom, RangeFull, RangeTo, RangeToInclusive};
use std::slice;

#[cfg(feature = "serde")]
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::grid::GridCell;
use crate::index::Column;
use crate::term::cell::ResetDiscriminant;

/// A row in the grid.
///
/// `inner` vide : la ligne est rangée dans `packed`, ou blanche si `packed`
/// l'est aussi. Les deux pleins : rouverte, mais pas modifiée.
#[derive(Clone, Debug)]
pub struct Row<T: GridCell> {
    inner: OnceCell<Vec<T>>,
    packed: Option<T::Packed>,

    /// Number of columns.
    columns: u32,

    /// Maximum number of occupied entries.
    ///
    /// This is the upper bound on the number of elements in the row, which have been modified
    /// since the last reset. All cells after this point are guaranteed to be equal.
    pub(crate) occ: u32,
}

impl<T: GridCell + PartialEq> PartialEq for Row<T> {
    fn eq(&self, other: &Self) -> bool {
        self.cells() == other.cells()
    }
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(rename = "Row")]
struct Plain<V> {
    inner: V,
    occ: usize,
}

#[cfg(feature = "serde")]
impl<T: GridCell + Serialize> Serialize for Row<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Plain { inner: self.cells(), occ: self.occ as usize }.serialize(s)
    }
}

#[cfg(feature = "serde")]
impl<'de, T: GridCell + Deserialize<'de>> Deserialize<'de> for Row<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Plain::<Vec<T>>::deserialize(d).map(|p| Row::from_vec(p.inner, p.occ))
    }
}

impl<T: GridCell> Row<T> {
    /// Create a new terminal row. Ses cases viendront au premier usage.
    #[inline]
    pub fn new(columns: usize) -> Row<T> {
        debug_assert!(columns >= 1);
        Row { inner: OnceCell::new(), packed: None, columns: columns as u32, occ: 0 }
    }

    #[inline]
    fn cells(&self) -> &Vec<T> {
        self.inner.get_or_init(|| self.open())
    }

    /// Cases à modifier : la forme rangée ne vaut plus.
    #[inline]
    fn cells_mut(&mut self) -> &mut Vec<T> {
        if self.inner.get().is_none() {
            let _ = self.inner.set(self.open());
        }
        if self.packed.is_some() {
            self.packed = None;
        }
        self.inner.get_mut().unwrap()
    }

    #[cold]
    #[inline(never)]
    fn open(&self) -> Vec<T> {
        let columns = self.columns as usize;
        let mut v = Vec::with_capacity(columns);
        if let Some(p) = &self.packed {
            T::unpack(p, &mut v);
        }
        v.resize_with(columns, T::default);
        v
    }

    /// Range la ligne et rend la place de ses cases.
    pub(crate) fn pack(&mut self) {
        let Some(v) = self.inner.take() else { return };
        if self.packed.is_none() {
            // `occ` n'y suffit pas : une ligne colorée puis élargie finit par du
            // blanc sans que son début le soit.
            let used = v.iter().rposition(|c| !c.is_blank()).map_or(0, |i| i + 1);
            self.packed = (used > 0).then(|| T::pack(&v[..used]));
            self.occ = used as u32;
        }
    }

    /// Rend les cases d'une ligne rouverte seulement pour être lue.
    #[inline]
    pub fn close(&mut self) {
        if self.packed.is_some() {
            self.inner.take();
        }
    }

    /// Longueur utile, si la ligne est rangée.
    #[inline]
    fn packed_len(&self) -> Option<usize> {
        self.inner.get().is_none().then(|| self.packed.as_ref().map_or(0, T::packed_len))
    }

    /// Ligne rangée qui finit par du blanc : elle ne continue pas sur la suivante.
    #[inline]
    pub(crate) fn ends_blank(&self) -> bool {
        self.packed_len().is_some_and(|n| n < self.columns as usize)
    }

    /// Increase the number of columns in the row.
    #[inline]
    pub fn grow(&mut self, columns: usize) {
        if self.len() >= columns {
            return;
        }

        self.columns = columns as u32;
        // Rangée, la suite est blanche par construction.
        if self.inner.get().is_some() {
            let cells = self.cells_mut();
            // Alacritty oublie ce cas : après `occ`, une ligne colorée puis
            // élargie n'est plus uniforme, et gardait sa couleur à l'effacement.
            let old = cells.len();
            let even = cells.last().is_some_and(T::is_blank);
            cells.resize_with(columns, T::default);
            if !even {
                self.touch(old);
            }
        }
    }

    /// Reduce the number of columns in the row.
    ///
    /// This will return all non-empty cells that were removed.
    pub fn shrink(&mut self, columns: usize) -> Option<Vec<T>> {
        if self.len() <= columns {
            return None;
        }
        if self.packed_len().is_some_and(|n| n <= columns) {
            self.columns = columns as u32;
            self.occ = min(self.occ, columns as u32);
            return None;
        }

        // Split off cells for a new row.
        let mut new_row = self.cells_mut().split_off(columns);
        let index = new_row.iter().rposition(|c| !c.is_empty()).map_or(0, |i| i + 1);
        new_row.truncate(index);

        self.columns = columns as u32;
        self.occ = min(self.occ, columns as u32);

        if new_row.is_empty() { None } else { Some(new_row) }
    }

    /// Reset all cells in the row to the `template` cell.
    #[inline]
    pub fn reset<D>(&mut self, template: &T)
    where
        T: ResetDiscriminant<D>,
        D: PartialEq,
    {
        if self.inner.get().is_none() {
            self.packed = None;
            self.occ = 0;
            if template.discriminant() == T::default().discriminant() {
                return;
            }
        }
        let mut occ = self.occ as usize;
        let cells = self.cells_mut();
        debug_assert!(!cells.is_empty());

        // Mark all cells as dirty if template cell changed.
        let len = cells.len();
        if cells[len - 1].discriminant() != template.discriminant() {
            occ = len;
        }

        // Reset every dirty cell in the row.
        for item in &mut cells[0..occ] {
            item.reset(template);
        }

        self.occ = 0;
    }

    #[inline]
    fn touch(&mut self, end: usize) {
        self.occ = max(self.occ, end as u32);
    }
}

#[allow(clippy::len_without_is_empty)]
impl<T: GridCell> Row<T> {
    #[inline]
    pub fn from_vec(vec: Vec<T>, occ: usize) -> Row<T> {
        Row { columns: vec.len() as u32, inner: OnceCell::from(vec), packed: None, occ: occ as u32 }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.columns as usize
    }

    #[inline]
    pub fn last(&self) -> Option<&T> {
        self.cells().last()
    }

    #[inline]
    pub fn last_mut(&mut self) -> Option<&mut T> {
        self.occ = self.columns;
        self.cells_mut().last_mut()
    }

    #[inline]
    pub fn append(&mut self, vec: &mut Vec<T>) {
        self.cells_mut().append(vec);
        self.columns = self.cells().len() as u32;
        self.occ = self.columns;
    }

    #[inline]
    pub fn append_front(&mut self, mut vec: Vec<T>) {
        self.occ += vec.len() as u32;

        let cells = self.cells_mut();
        vec.append(cells);
        *cells = vec;
        self.columns = self.cells().len() as u32;
    }

    /// Check if all cells in the row are empty.
    #[inline]
    pub fn is_clear(&self) -> bool {
        self.packed_len() == Some(0) || self.cells().iter().all(GridCell::is_empty)
    }

    #[inline]
    pub fn front_split_off(&mut self, at: usize) -> Vec<T> {
        self.occ = self.occ.saturating_sub(at as u32);

        let cells = self.cells_mut();
        let mut split = cells.split_off(at);
        std::mem::swap(&mut split, cells);
        self.columns = self.cells().len() as u32;
        split
    }

    /// Octets pris sur le tas, pour les mesures.
    pub fn weight(&self) -> usize {
        self.inner.get().map_or(0, |v| v.capacity() * size_of::<T>()) + self.packed.as_ref().map_or(0, T::packed_weight)
    }
}

impl<'a, T: GridCell> IntoIterator for &'a Row<T> {
    type IntoIter = slice::Iter<'a, T>;
    type Item = &'a T;

    #[inline]
    fn into_iter(self) -> slice::Iter<'a, T> {
        self.cells().iter()
    }
}

impl<'a, T: GridCell> IntoIterator for &'a mut Row<T> {
    type IntoIter = slice::IterMut<'a, T>;
    type Item = &'a mut T;

    #[inline]
    fn into_iter(self) -> slice::IterMut<'a, T> {
        self.occ = self.columns;
        self.cells_mut().iter_mut()
    }
}

impl<T: GridCell> Index<Column> for Row<T> {
    type Output = T;

    #[inline]
    fn index(&self, index: Column) -> &T {
        &self.cells()[index.0]
    }
}

impl<T: GridCell> IndexMut<Column> for Row<T> {
    #[inline]
    fn index_mut(&mut self, index: Column) -> &mut T {
        self.touch(*index + 1);
        &mut self.cells_mut()[index.0]
    }
}

impl<T: GridCell> Index<Range<Column>> for Row<T> {
    type Output = [T];

    #[inline]
    fn index(&self, index: Range<Column>) -> &[T] {
        &self.cells()[(index.start.0)..(index.end.0)]
    }
}

impl<T: GridCell> IndexMut<Range<Column>> for Row<T> {
    #[inline]
    fn index_mut(&mut self, index: Range<Column>) -> &mut [T] {
        self.touch(*index.end);
        &mut self.cells_mut()[(index.start.0)..(index.end.0)]
    }
}

impl<T: GridCell> Index<RangeTo<Column>> for Row<T> {
    type Output = [T];

    #[inline]
    fn index(&self, index: RangeTo<Column>) -> &[T] {
        &self.cells()[..(index.end.0)]
    }
}

impl<T: GridCell> IndexMut<RangeTo<Column>> for Row<T> {
    #[inline]
    fn index_mut(&mut self, index: RangeTo<Column>) -> &mut [T] {
        self.touch(*index.end);
        &mut self.cells_mut()[..(index.end.0)]
    }
}

impl<T: GridCell> Index<RangeFrom<Column>> for Row<T> {
    type Output = [T];

    #[inline]
    fn index(&self, index: RangeFrom<Column>) -> &[T] {
        &self.cells()[(index.start.0)..]
    }
}

impl<T: GridCell> IndexMut<RangeFrom<Column>> for Row<T> {
    #[inline]
    fn index_mut(&mut self, index: RangeFrom<Column>) -> &mut [T] {
        self.occ = self.columns;
        &mut self.cells_mut()[(index.start.0)..]
    }
}

impl<T: GridCell> Index<RangeFull> for Row<T> {
    type Output = [T];

    #[inline]
    fn index(&self, _: RangeFull) -> &[T] {
        &self.cells()[..]
    }
}

impl<T: GridCell> IndexMut<RangeFull> for Row<T> {
    #[inline]
    fn index_mut(&mut self, _: RangeFull) -> &mut [T] {
        self.occ = self.columns;
        &mut self.cells_mut()[..]
    }
}

impl<T: GridCell> Index<RangeToInclusive<Column>> for Row<T> {
    type Output = [T];

    #[inline]
    fn index(&self, index: RangeToInclusive<Column>) -> &[T] {
        &self.cells()[..=(index.end.0)]
    }
}

impl<T: GridCell> IndexMut<RangeToInclusive<Column>> for Row<T> {
    #[inline]
    fn index_mut(&mut self, index: RangeToInclusive<Column>) -> &mut [T] {
        self.touch(*index.end + 1);
        &mut self.cells_mut()[..=(index.end.0)]
    }
}
