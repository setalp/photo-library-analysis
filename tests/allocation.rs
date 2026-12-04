use library_atlas::allocation::largest_remainders;
#[test]
fn weighted_rounding_preserves_totals_with_fixed_ties() {
    assert_eq!(largest_remainders(3, &[1, 1, 1, 1, 1]), [1, 1, 1, 0, 0]);
    assert_eq!(largest_remainders(7, &[2, 1, 1]), [3, 2, 2]);
    assert_eq!(largest_remainders(0, &[1, 1]), [0, 0]);
    for total in 0..100 {
        assert_eq!(
            largest_remainders(total, &[2, 7, 1, 9, 3])
                .iter()
                .sum::<usize>(),
            total
        );
    }
}
