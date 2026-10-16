//! Vertex coloring: vertices of one color share no element, so a color's
//! vertices can all be updated at once.

/// Greedy coloring of a graph given as adjacency lists, most-connected
/// vertices first. Returns the vertices of each color.
pub fn color(adjacency: &[Vec<u32>]) -> Vec<Vec<u32>> {
    let n = adjacency.len();
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_by_key(|&v| std::cmp::Reverse(adjacency[v as usize].len()));
    let mut color_of = vec![u32::MAX; n];
    let mut used: Vec<bool> = Vec::new();
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for v in order {
        used.clear();
        used.resize(groups.len() + 1, false);
        for &u in &adjacency[v as usize] {
            let c = color_of[u as usize];
            if (c as usize) < used.len() {
                used[c as usize] = true;
            }
        }
        let c = used.iter().position(|&u| !u).unwrap();
        if c == groups.len() {
            groups.push(Vec::new());
        }
        groups[c].push(v);
        color_of[v as usize] = c as u32;
    }
    for g in &mut groups {
        g.sort_unstable();
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_never_share_a_color() {
        // A 5-cycle with a chord needs three colors.
        let edges = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 0), (0, 2)];
        let mut adj = vec![Vec::new(); 5];
        for (a, b) in edges {
            adj[a].push(b as u32);
            adj[b].push(a as u32);
        }
        let groups = color(&adj);
        assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), 5);
        for g in &groups {
            for (a, b) in edges {
                assert!(!(g.contains(&(a as u32)) && g.contains(&(b as u32))));
            }
        }
        assert_eq!(groups.len(), 3);
    }
}
