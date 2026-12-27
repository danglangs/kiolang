//! P35: forwarding single-use temporaries, a peephole over each emitted function body.
//! `local.set X; local.get X` becomes `local.tee X`, or nothing when that get is X's only read
//! in the function (the value stays on the stack). Only adjacent pairs: nothing between them,
//! so no label, block boundary or branch. Locals keep their slots. Removing a pair can make
//! the set before it adjacent to a get; that pair is forwarded too.

use std::collections::HashMap;
use wasm_encoder::{Encode, Instruction};
use wasmparser::{BinaryReader, Operator, OperatorsReader};

pub(crate) fn forward(code: &[u8]) -> Vec<u8> {
    let mut ops = Vec::new();
    let mut gets = HashMap::<u32, u32>::new();
    let mut r = OperatorsReader::new(BinaryReader::new(code, 0));
    while !r.eof() {
        let (op, at) = r.read_with_offset().expect("codegen emits valid code");
        if let Operator::LocalGet { local_index } = op {
            *gets.entry(local_index).or_default() += 1;
        }
        ops.push((op, at as usize));
    }
    let mut out = Vec::with_capacity(code.len());
    // Each instruction kept so far: where it starts in `out`, and its local if a `local.set`.
    let mut kept: Vec<(usize, Option<u32>)> = Vec::new();
    for (i, (op, at)) in ops.iter().enumerate() {
        let start = out.len();
        match (op, kept.last()) {
            (Operator::LocalGet { local_index: x }, Some(&(set, Some(y)))) if *x == y => {
                out.truncate(set);
                kept.pop();
                if gets[x] > 1 {
                    Instruction::LocalTee(*x).encode(&mut out);
                    kept.push((set, None));
                }
                continue;
            }
            _ => {}
        }
        let end = ops.get(i + 1).map_or(code.len(), |o| o.1);
        out.extend_from_slice(&code[*at..end]);
        let set = match op {
            Operator::LocalSet { local_index } => Some(*local_index),
            _ => None,
        };
        kept.push((start, set));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::forward;
    use wasm_encoder::{BlockType::Empty, Encode, Instruction, Instruction::*};

    fn code(is: &[Instruction]) -> Vec<u8> {
        let mut out = Vec::new();
        is.iter().for_each(|i| i.encode(&mut out));
        out
    }

    fn forwards(before: &[Instruction], after: &[Instruction]) {
        assert_eq!(forward(&code(before)), code(after), "{before:?}");
    }

    #[test]
    fn a_lone_read_is_forwarded_away() {
        forwards(
            &[I64Const(1), LocalSet(0), LocalGet(0), Drop, End],
            &[I64Const(1), Drop, End],
        );
    }

    #[test]
    fn a_local_read_again_is_teed() {
        forwards(
            &[I64Const(1), LocalSet(0), LocalGet(0), Drop, LocalGet(0), Drop, End],
            &[I64Const(1), LocalTee(0), Drop, LocalGet(0), Drop, End],
        );
    }

    #[test]
    fn inside_blocks_and_loops() {
        forwards(
            &[
                Block(Empty),
                Loop(Empty),
                I64Const(1),
                LocalSet(0),
                LocalGet(0),
                Drop,
                End,
                End,
                End,
            ],
            &[Block(Empty), Loop(Empty), I64Const(1), Drop, End, End, End],
        );
        forwards(
            &[
                Loop(Empty),
                I64Const(1),
                LocalSet(0),
                LocalGet(0),
                Drop,
                LocalGet(0),
                Drop,
                End,
                End,
            ],
            &[Loop(Empty), I64Const(1), LocalTee(0), Drop, LocalGet(0), Drop, End, End],
        );
    }

    #[test]
    fn not_across_a_label_or_branch() {
        for kept in [
            &[Block(Empty), I64Const(1), LocalSet(0), End, LocalGet(0), Drop, End][..],
            &[I64Const(1), LocalSet(0), Block(Empty), LocalGet(0), Drop, End, End],
            &[I64Const(1), LocalSet(0), Loop(Empty), LocalGet(0), Drop, End, End],
            &[
                Block(Empty),
                I64Const(1),
                LocalSet(0),
                Br(0),
                LocalGet(0),
                Drop,
                End,
                End,
            ],
            &[I64Const(1), LocalSet(0), LocalGet(1), Drop, End],
        ] {
            forwards(kept, kept);
        }
    }

    #[test]
    fn a_pair_made_adjacent_is_forwarded() {
        forwards(
            &[
                I64Const(1),
                I64Const(2),
                LocalSet(0),
                LocalSet(1),
                LocalGet(1),
                LocalGet(0),
                Drop,
                Drop,
                End,
            ],
            &[I64Const(1), I64Const(2), Drop, Drop, End],
        );
    }
}
