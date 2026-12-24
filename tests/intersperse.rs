use rayon::prelude::*;

#[test]
fn check_intersperse() {
    let v: Vec<_> = (0..1000).into_par_iter().intersperse(-1).collect();
    assert_eq!(v.len(), 1999);
    for (i, x) in v.into_iter().enumerate() {
        assert_eq!(x, if i % 2 == 0 { i as i32 / 2 } else { -1 });
    }
}

#[test]
fn check_intersperse_again() {
    let v: Vec<_> = (0..1000)
        .into_par_iter()
        .intersperse(-1)
        .intersperse(-2)
        .collect();
    assert_eq!(v.len(), 3997);
    for (i, x) in v.into_iter().enumerate() {
        let y = match i % 4 {
            0 => i as i32 / 4,
            2 => -1,
            _ => -2,
        };
        assert_eq!(x, y);
    }
}

#[test]
fn check_intersperse_unindexed() {
    let v: Vec<_> = (0..1000).map(|i| i.to_string()).collect();
    let s = v.join(",");
    let s2 = v.join(";");
    let par: String = s.par_split(',').intersperse(";").collect();
    assert_eq!(par, s2);
}

#[test]
fn check_intersperse_producer() {
    (0..1000)
        .into_par_iter()
        .intersperse(-1)
        .zip_eq(0..1999)
        .for_each(|(x, i)| {
            assert_eq!(x, if i % 2 == 0 { i / 2 } else { -1 });
        });
}

#[test]
fn check_intersperse_rev() {
    (0..1000)
        .into_par_iter()
        .intersperse(-1)
        .zip_eq(0..1999)
        .rev()
        .for_each(|(x, i)| {
            assert_eq!(x, if i % 2 == 0 { i / 2 } else { -1 });
        });
}

#[test]
fn check_intersperse_unindexed_empty_left() {
    // The left split may produce no items, so the result must not start
    // with a separator.
    let v: Vec<_> = (0..8)
        .into_par_iter()
        .filter(|&x| x >= 4)
        .intersperse(-1)
        .collect();
    assert_eq!(v, [4, -1, 5, -1, 6, -1, 7]);

    let v: Vec<_> = (0..4)
        .into_par_iter()
        .by_uniform_blocks(4)
        .intersperse(-1)
        .collect();
    assert_eq!(v, [0, -1, 1, -1, 2, -1, 3]);

    let v: Vec<_> = (0..100)
        .into_par_iter()
        .by_exponential_blocks()
        .intersperse(-1)
        .collect();
    assert_eq!(v.len(), 199);
    assert_eq!(v.first(), Some(&0));
    assert_eq!(v.last(), Some(&99));

    // Everything filtered out, and a single surviving item.
    let v: Vec<_> = (0..8)
        .into_par_iter()
        .filter(|_| false)
        .intersperse(-1)
        .collect();
    assert!(v.is_empty());

    let v: Vec<_> = (0..8)
        .into_par_iter()
        .filter(|&x| x == 7)
        .intersperse(-1)
        .collect();
    assert_eq!(v, [7]);
}
