//! .NET's `List<T>.Sort(Comparison<T>)` (ArraySortHelper<T>.IntrospectiveSort). SPICA sorts the RawData section
//! with a comparer that is not a total order (it says "after" for any two different non-texture owners), so only
//! the exact algorithm gives the same buffer order. Checked against .NET 9 by `BchBuild nettest`.

use std::cmp::Ordering;

pub fn net_sort<T: Clone, F: FnMut(&T, &T) -> i32>(keys: &mut [T], mut cmp: F) {
    if keys.len() > 1 {
        let depth = 2 * ((usize::BITS - 1 - keys.len().leading_zeros()) as i32 + 1);
        intro_sort(keys, depth, &mut cmp);
    }
}

fn swap_if_greater<T, F: FnMut(&T, &T) -> i32>(k: &mut [T], cmp: &mut F, i: usize, j: usize) {
    if cmp(&k[i], &k[j]) > 0 { k.swap(i, j); }
}

fn intro_sort<T: Clone, F: FnMut(&T, &T) -> i32>(keys: &mut [T], mut depth: i32, cmp: &mut F) {
    let mut size = keys.len();
    while size > 1 {
        if size <= 16 {
            if size == 2 {
                swap_if_greater(keys, cmp, 0, 1);
                return;
            }
            if size == 3 {
                swap_if_greater(keys, cmp, 0, 1);
                swap_if_greater(keys, cmp, 0, 2);
                swap_if_greater(keys, cmp, 1, 2);
                return;
            }
            insertion_sort(&mut keys[..size], cmp);
            return;
        }
        if depth == 0 {
            heap_sort(&mut keys[..size], cmp);
            return;
        }
        depth -= 1;
        let p = pick_pivot_and_partition(&mut keys[..size], cmp);
        intro_sort(&mut keys[p + 1..size], depth, cmp);
        size = p;
    }
}

fn pick_pivot_and_partition<T: Clone, F: FnMut(&T, &T) -> i32>(k: &mut [T], cmp: &mut F) -> usize {
    let hi = k.len() - 1;
    let middle = hi >> 1;
    swap_if_greater(k, cmp, 0, middle);
    swap_if_greater(k, cmp, 0, hi);
    swap_if_greater(k, cmp, middle, hi);
    let pivot = k[middle].clone();
    k.swap(middle, hi - 1);
    let (mut left, mut right) = (0usize, hi - 1);
    while left < right {
        loop {
            left += 1;
            if cmp(&k[left], &pivot) >= 0 { break; }
        }
        loop {
            right -= 1;
            if cmp(&pivot, &k[right]) >= 0 { break; }
        }
        if left >= right { break; }
        k.swap(left, right);
    }
    if left != hi - 1 { k.swap(left, hi - 1); }
    left
}

fn heap_sort<T: Clone, F: FnMut(&T, &T) -> i32>(k: &mut [T], cmp: &mut F) {
    let n = k.len();
    let mut i = n >> 1;
    while i >= 1 {
        down_heap(k, i, n, cmp);
        i -= 1;
    }
    let mut i = n;
    while i > 1 {
        k.swap(0, i - 1);
        down_heap(k, 1, i - 1, cmp);
        i -= 1;
    }
}

fn down_heap<T: Clone, F: FnMut(&T, &T) -> i32>(k: &mut [T], mut i: usize, n: usize, cmp: &mut F) {
    let d = k[i - 1].clone();
    while i <= n >> 1 {
        let mut child = 2 * i;
        if child < n && cmp(&k[child - 1], &k[child]) < 0 { child += 1; }
        if cmp(&d, &k[child - 1]) >= 0 { break; }
        k[i - 1] = k[child - 1].clone();
        i = child;
    }
    k[i - 1] = d;
}

fn insertion_sort<T: Clone, F: FnMut(&T, &T) -> i32>(k: &mut [T], cmp: &mut F) {
    for i in 0..k.len() - 1 {
        let t = k[i + 1].clone();
        let mut j = i as isize;
        while j >= 0 && cmp(&t, &k[j as usize]) < 0 {
            k[(j + 1) as usize] = k[j as usize].clone();
            j -= 1;
        }
        k[(j + 1) as usize] = t;
    }
}

pub fn ord_i32(o: Ordering) -> i32 { match o { Ordering::Less => -1, Ordering::Equal => 0, Ordering::Greater => 1 } }

#[cfg(test)]
mod tests {
    use super::*;

    /// build/rp/h3d/nettest.txt from `BchBuild nettest` (skipped when absent)
    #[test]
    fn matches_dotnet_list_sort() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../build/rp/h3d/nettest.txt");
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let mut n = 0;
        for line in text.lines().filter_map(|l| l.strip_prefix("sort ")) {
            let (tags, want) = line.split_once(';').unwrap();
            let tags: Vec<i32> = tags.split(',').map(|t| t.parse().unwrap()).collect();
            let mut items: Vec<(i32, usize)> = tags.iter().copied().zip(0..).collect();
            net_sort(&mut items, |l, r| if l.0 == r.0 { 0 } else if l.0 == 0 { -1 } else { 1 });
            let got: Vec<String> = items.iter().map(|x| x.1.to_string()).collect();
            assert_eq!(got.join(","), want, "tags {tags:?}");
            n += 1;
        }
        assert!(n > 1000);
    }
}
