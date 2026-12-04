//! Deterministic integer allocation; ties follow the frozen category order.
pub fn largest_remainders(total: usize, weights: &[usize]) -> Vec<usize> {
    let sum: usize = weights.iter().sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut result: Vec<_> = weights.iter().map(|w| total * w / sum).collect();
    let mut ranks: Vec<_> = (0..weights.len()).collect();
    ranks.sort_by_key(|&i| (std::cmp::Reverse(total * weights[i] % sum), i));
    let left = total - result.iter().sum::<usize>();
    for i in ranks.into_iter().take(left) {
        result[i] += 1;
    }
    result
}
