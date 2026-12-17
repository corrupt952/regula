use std::fmt::Write as _;

const CONTEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

pub(crate) fn unified(path: &str, before: &str, after: &str) -> String {
    let old: Vec<&str> = before.split_inclusive('\n').collect();
    let new: Vec<&str> = after.split_inclusive('\n').collect();
    let ops = script(&old, &new);
    let path = crate::report::one_line(path);
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let changes: Vec<usize> = (0..ops.len()).filter(|&index| !matches!(ops[index], Op::Equal(..))).collect();
    let mut at = 0;
    while at < changes.len() {
        let mut last = at;
        while last + 1 < changes.len() && changes[last + 1] - changes[last] <= 2 * CONTEXT + 1 {
            last += 1;
        }
        let first = changes[at].saturating_sub(CONTEXT);
        let end = (changes[last] + CONTEXT + 1).min(ops.len());
        hunk(&mut out, &ops[first..end], &old, &new);
        at = last + 1;
    }
    out
}

fn hunk(out: &mut String, ops: &[Op], old: &[&str], new: &[&str]) {
    let (mut old_start, mut new_start, mut old_count, mut new_count) = (None, None, 0, 0);
    for op in ops {
        let (old_line, new_line) = match *op {
            Op::Equal(a, b) => (Some(a), Some(b)),
            Op::Delete(a) => (Some(a), None),
            Op::Insert(b) => (None, Some(b)),
        };
        if let Some(a) = old_line {
            old_start.get_or_insert(a + 1);
            old_count += 1;
        }
        if let Some(b) = new_line {
            new_start.get_or_insert(b + 1);
            new_count += 1;
        }
    }
    let range = |start: Option<usize>, count: usize| match (start, count) {
        (Some(start), 1) => start.to_string(),
        (Some(start), count) => format!("{start},{count}"),
        (None, _) => "0,0".to_string(),
    };
    let _ = writeln!(out, "@@ -{} +{} @@", range(old_start, old_count), range(new_start, new_count));
    for op in ops {
        let (mark, line) = match *op {
            Op::Equal(a, _) => (' ', old[a]),
            Op::Delete(a) => ('-', old[a]),
            Op::Insert(b) => ('+', new[b]),
        };
        out.push(mark);
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    }
}

fn script(old: &[&str], new: &[&str]) -> Vec<Op> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[prefix..old.len() - suffix], &new[prefix..new.len() - suffix]);
    let mut ops: Vec<Op> = (0..prefix).map(|index| Op::Equal(index, index)).collect();
    ops.extend(middle(a, b).into_iter().map(|op| match op {
        Op::Equal(x, y) => Op::Equal(x + prefix, y + prefix),
        Op::Delete(x) => Op::Delete(x + prefix),
        Op::Insert(y) => Op::Insert(y + prefix),
    }));
    let (old_tail, new_tail) = (old.len() - suffix, new.len() - suffix);
    ops.extend((0..suffix).map(|index| Op::Equal(old_tail + index, new_tail + index)));
    ops
}

const MAX_EDIT_DISTANCE: isize = 4096;

enum Task {
    Range(usize, usize, usize, usize),
    Emit(Op),
}

fn middle(a: &[&str], b: &[&str]) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut tasks = vec![Task::Range(0, a.len(), 0, b.len())];
    while let Some(task) = tasks.pop() {
        let (mut a0, a1, mut b0, b1) = match task {
            Task::Emit(op) => {
                ops.push(op);
                continue;
            }
            Task::Range(a0, a1, b0, b1) => (a0, a1, b0, b1),
        };
        while a0 < a1 && b0 < b1 && a[a0] == b[b0] {
            ops.push(Op::Equal(a0, b0));
            a0 += 1;
            b0 += 1;
        }
        let mut suffix = 0;
        while a0 < a1 - suffix && b0 < b1 - suffix && a[a1 - 1 - suffix] == b[b1 - 1 - suffix] {
            suffix += 1;
        }
        let (a_end, b_end) = (a1 - suffix, b1 - suffix);
        for at in (0..suffix).rev() {
            tasks.push(Task::Emit(Op::Equal(a_end + at, b_end + at)));
        }
        if a0 == a_end {
            ops.extend((b0..b_end).map(Op::Insert));
        } else if b0 == b_end {
            ops.extend((a0..a_end).map(Op::Delete));
        } else {
            match bisect(&a[a0..a_end], &b[b0..b_end]) {
                Some((x, y)) => {
                    tasks.push(Task::Range(a0 + x, a_end, b0 + y, b_end));
                    tasks.push(Task::Range(a0, a0 + x, b0, b0 + y));
                }
                None => {
                    ops.extend((a0..a_end).map(Op::Delete));
                    ops.extend((b0..b_end).map(Op::Insert));
                }
            }
        }
    }
    ops
}

fn bisect(a: &[&str], b: &[&str]) -> Option<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = ((n + m + 1) / 2).min(MAX_EDIT_DISTANCE);
    let offset = max + 1;
    let length = (2 * max + 3) as usize;
    let mut forward = vec![-1isize; length];
    let mut backward = vec![-1isize; length];
    forward[(offset + 1) as usize] = 0;
    backward[(offset + 1) as usize] = 0;
    let delta = n - m;
    let odd = delta % 2 != 0;
    let at = |k: isize| usize::try_from(offset + k).ok().filter(|&index| index < length);
    for d in 0..=max {
        for k in (-d..=d).step_by(2) {
            let index = at(k)?;
            let mut x = if k == -d || (k != d && forward[index - 1] < forward[index + 1]) {
                forward[index + 1]
            } else {
                forward[index - 1] + 1
            };
            let mut y = x - k;
            while x < n && (0..m).contains(&y) && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            forward[index] = x;
            if odd
                && x <= n
                && (0..=m).contains(&y)
                && let Some(other) = at(delta - k)
                && backward[other] >= 0
                && x + backward[other] >= n
                && (1..n + m).contains(&(x + y))
            {
                return Some((x as usize, y as usize));
            }
        }
        for k in (-d..=d).step_by(2) {
            let index = at(k)?;
            let mut x = if k == -d || (k != d && backward[index - 1] < backward[index + 1]) {
                backward[index + 1]
            } else {
                backward[index - 1] + 1
            };
            let mut y = x - k;
            while x < n && (0..m).contains(&y) && a[(n - x - 1) as usize] == b[(m - y - 1) as usize] {
                x += 1;
                y += 1;
            }
            backward[index] = x;
            if !odd
                && x <= n
                && (0..=m).contains(&y)
                && let Some(other) = at(delta - k)
                && forward[other] >= 0
                && forward[other] + x >= n
            {
                let split_x = forward[other];
                let split_y = split_x - (delta - k);
                if (0..=n).contains(&split_x) && (0..=m).contains(&split_y) && (1..n + m).contains(&(split_x + split_y))
                {
                    return Some((split_x as usize, split_y as usize));
                }
            }
        }
    }
    None
}

#[cfg(test)]
#[expect(non_snake_case, reason = "test names read subject_Condition_Outcome")]
mod tests {
    use super::*;

    #[test]
    fn unified_WithOneChangedLine_PrintsOneHunkWithContext() {
        let before = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let after = "a\nb\nc\nd\nE\nf\ng\nh\n";

        let patch = unified("A.swift", before, after);

        assert_eq!(patch, "--- a/A.swift\n+++ b/A.swift\n@@ -2,7 +2,7 @@\n b\n c\n d\n-e\n+E\n f\n g\n h\n");
    }

    #[test]
    fn unified_WithChangesFarApart_PrintsTwoHunks() {
        let before: String = (1..=20).map(|line| format!("{line}\n")).collect();
        let after: String = (1..=20)
            .map(|line| match line {
                2 => "two\n".to_string(),
                19 => "nineteen\n".to_string(),
                line => format!("{line}\n"),
            })
            .collect();

        let patch = unified("A.swift", &before, &after);

        assert_eq!(patch.matches("@@ ").count(), 2, "{patch}");
        assert!(patch.contains("@@ -1,5 +1,5 @@\n 1\n-2\n+two\n 3\n 4\n 5\n"), "{patch}");
        assert!(patch.contains("@@ -16,5 +16,5 @@\n 16\n 17\n 18\n-19\n+nineteen\n 20\n"), "{patch}");
    }

    #[test]
    fn unified_WithAnInsertionAtTheStart_CountsFromLineZero() {
        let patch = unified("A.swift", "a\n", "import B\na\n");

        assert_eq!(patch, "--- a/A.swift\n+++ b/A.swift\n@@ -1 +1,2 @@\n+import B\n a\n");
    }

    #[test]
    fn unified_WithoutAFinalNewline_MarksIt() {
        let patch = unified("A.swift", "a\nb", "a\nc");

        assert_eq!(
            patch,
            "--- a/A.swift\n+++ b/A.swift\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn script_WithScatteredEdits_RebuildsBothSides() {
        let old = ["a\n", "b\n", "c\n", "a\n", "b\n", "b\n", "a\n"];
        let new = ["c\n", "b\n", "a\n", "b\n", "a\n", "c\n"];

        let ops = script(&old, &new);

        let rebuilt_old: Vec<&str> = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Equal(a, _) | Op::Delete(a) => Some(old[a]),
                Op::Insert(_) => None,
            })
            .collect();
        let rebuilt_new: Vec<&str> = ops
            .iter()
            .filter_map(|op| match *op {
                Op::Equal(_, b) | Op::Insert(b) => Some(new[b]),
                Op::Delete(_) => None,
            })
            .collect();
        assert_eq!(rebuilt_old, old);
        assert_eq!(rebuilt_new, new);
        assert_eq!(ops.iter().filter(|op| !matches!(op, Op::Equal(..))).count(), 5);
    }

    #[test]
    fn unified_WithEveryLineChanged_ReplacesEveryLine() {
        let before: String = (0..5000).map(|index| format!("a{index}\n")).collect();
        let after: String = (0..5000).map(|index| format!("b{index}\n")).collect();

        let patch = unified("A.swift", &before, &after);

        assert!(patch.contains("@@ -1,5000 +1,5000 @@"), "{}", &patch[..200]);
        assert_eq!(patch.lines().filter(|line| line.starts_with('-') && !line.starts_with("---")).count(), 5000);
        assert_eq!(patch.lines().filter(|line| line.starts_with('+') && !line.starts_with("+++")).count(), 5000);
    }

    #[test]
    fn unified_WithEveryOtherLineChanged_KeepsTheUnchangedLinesAsContext() {
        let before: String =
            (0..1500).map(|index| format!("fileprivate let x{index} = 1\nlet y{index} = 2\n")).collect();
        let after: String = (0..1500).map(|index| format!("private let x{index} = 1\nlet y{index} = 2\n")).collect();

        let patch = unified("A.swift", &before, &after);

        assert_eq!(patch.lines().filter(|line| line.starts_with('-') && !line.starts_with("---")).count(), 1500);
        assert_eq!(patch.lines().filter(|line| line.starts_with('+') && !line.starts_with("+++")).count(), 1500);
        assert_eq!(patch.lines().filter(|line| line.starts_with(" let y")).count(), 1500);
    }

    #[test]
    fn script_WithRandomSequences_RebuildsBothSidesWithTheFewestChanges() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let alphabet = ["a\n", "b\n", "c\n", "d\n"];
        for _ in 0..500 {
            let old: Vec<&str> = (0..next(40)).map(|_| alphabet[next(4) as usize]).collect();
            let new: Vec<&str> = (0..next(40)).map(|_| alphabet[next(4) as usize]).collect();

            let ops = script(&old, &new);

            let rebuilt_old: Vec<&str> = ops
                .iter()
                .filter_map(|op| match *op {
                    Op::Equal(a, _) | Op::Delete(a) => Some(old[a]),
                    Op::Insert(_) => None,
                })
                .collect();
            let rebuilt_new: Vec<&str> = ops
                .iter()
                .filter_map(|op| match *op {
                    Op::Equal(_, b) | Op::Insert(b) => Some(new[b]),
                    Op::Delete(_) => None,
                })
                .collect();
            assert_eq!(rebuilt_old, old);
            assert_eq!(rebuilt_new, new);
            let mut lcs = vec![vec![0usize; new.len() + 1]; old.len() + 1];
            for i in (0..old.len()).rev() {
                for j in (0..new.len()).rev() {
                    lcs[i][j] = if old[i] == new[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
                }
            }
            let changes = ops.iter().filter(|op| !matches!(op, Op::Equal(..))).count();
            assert_eq!(changes, old.len() + new.len() - 2 * lcs[0][0], "{old:?} {new:?}");
        }
    }
}
