use crate::expressions::types::CellReferenceIndex;
use crate::{
    calc_result::CalcResult, expressions::parser::Node, expressions::token::Error, model::Model,
};

impl<'a> Model<'a> {
    // PERMUT(number, number_chosen) = n! / (n-k)! = n*(n-1)*...*(n-k+1)
    pub(crate) fn fn_permut(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }

        // pureoffice: as i64 numbers from 10^19 on are all the same
        let n = match self.get_number(&args[0], cell) {
            Ok(v) => v.floor(),
            Err(e) => return e,
        };

        let k = match self.get_number(&args[1], cell) {
            Ok(v) => v.floor(),
            Err(e) => return e,
        };

        if n < 0.0 || k < 0.0 || k > n {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "PERMUT: requires 0 ≤ k ≤ n".to_string(),
            );
        }

        // n * (n-1) * ... * (n-k+1)
        // pureoffice: not all k of them, it is infinite after 171 at the latest
        let first = n - k + 1.0;
        let mut result = 1.0;
        let mut i = 0.0;
        while i < k && result < f64::INFINITY {
            result *= first + i;
            i += 1.0;
        }
        CalcResult::Number(result)
    }

    // PERMUTATIONA(number, number_chosen) = n^k (permutations with repetition)
    pub(crate) fn fn_permutationa(
        &mut self,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> CalcResult {
        if args.len() != 2 {
            return CalcResult::new_args_number_error(cell);
        }

        let n = match self.get_number(&args[0], cell) {
            Ok(v) => v.floor(),
            Err(e) => return e,
        };

        let k = match self.get_number(&args[1], cell) {
            Ok(v) => v.floor(),
            Err(e) => return e,
        };

        if n < 0.0 || k < 0.0 {
            return CalcResult::new_error(
                Error::NUM,
                cell,
                "PERMUTATIONA: requires n ≥ 0 and k ≥ 0".to_string(),
            );
        }

        let result = n.powf(k);
        CalcResult::Number(result)
    }
}
