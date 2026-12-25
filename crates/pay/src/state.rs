//! The states of an order and the moves between them, as data (40-payments.md 3).

use blance_shapes::OrderState::{
    self, Cancelled, Closed, Created, Credited, Expired, Failed, NeedsReview, Pending, Reversed,
};

/// Who may make a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The provider's word, the customer or a job.
    Itself,
    /// Only the decision of an operator.
    Operator,
}

/// Every move that is allowed. What is not here never happens.
pub const MOVES: &[(OrderState, OrderState, By)] = &[
    (Created, Pending, By::Itself),
    (Created, Credited, By::Itself),
    (Created, Failed, By::Itself),
    (Created, Expired, By::Itself),
    (Created, Cancelled, By::Itself),
    (Created, NeedsReview, By::Itself),
    (Pending, Credited, By::Itself),
    (Pending, Failed, By::Itself),
    (Pending, Expired, By::Itself),
    (Pending, Cancelled, By::Itself),
    (Pending, NeedsReview, By::Itself),
    // Late money is honoured (PAR-209).
    (Failed, Credited, By::Itself),
    (Failed, NeedsReview, By::Itself),
    (Expired, Credited, By::Itself),
    (Expired, NeedsReview, By::Itself),
    (Expired, Closed, By::Operator),
    (Cancelled, Credited, By::Itself),
    (Cancelled, NeedsReview, By::Itself),
    (NeedsReview, Credited, By::Operator),
    (NeedsReview, Closed, By::Operator),
    // The final word of an operator, which only an operator can take back (PAR-210).
    (Closed, Credited, By::Operator),
    (Credited, Reversed, By::Operator),
    (Reversed, Reversed, By::Operator),
];

/// Whether an order may go from one state to the other, and by whose hand. An operator may do what happens by itself.
pub fn may_move(from: OrderState, to: OrderState, by: By) -> bool {
    MOVES.iter().any(|(f, t, who)| *f == from && *t == to && (*who == By::Itself || by == By::Operator))
}

/// Whether a payment that arrives now is credited without asking anybody.
pub fn is_payable(state: OrderState) -> bool {
    may_move(state, Credited, By::Itself)
}

/// Whether the customer still has to do something: such an order can be paid, cancelled and runs out.
pub const fn is_open(state: OrderState) -> bool {
    matches!(state, Created | Pending)
}

/// Whether an operator can add the credit or close the order.
pub const fn is_decidable(state: OrderState) -> bool {
    matches!(state, NeedsReview | Expired | Closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of the contract, row by row: what happens by itself, and what only an operator does.
    fn contract(from: OrderState) -> (&'static [OrderState], &'static [OrderState]) {
        match from {
            Created => (&[Pending, Credited, Failed, Expired, Cancelled, NeedsReview], &[]),
            Pending => (&[Credited, Failed, Expired, Cancelled, NeedsReview], &[]),
            Failed | Cancelled => (&[Credited, NeedsReview], &[]),
            Expired => (&[Credited, NeedsReview], &[Closed]),
            NeedsReview => (&[], &[Credited, Closed]),
            Closed => (&[], &[Credited]),
            Credited | Reversed => (&[], &[Reversed]),
        }
    }

    // PAR-208
    #[test]
    fn payments_3_every_pair_of_states_is_allowed_exactly_as_the_table_says() {
        for from in OrderState::ALL {
            let (alone, decided) = contract(from);
            for to in OrderState::ALL {
                let pair = format!("{from:?} -> {to:?}");
                assert_eq!(may_move(from, to, By::Itself), alone.contains(&to), "{pair} by itself");
                let by_operator = alone.contains(&to) || decided.contains(&to);
                assert_eq!(may_move(from, to, By::Operator), by_operator, "{pair} by an operator");
            }
        }
        let doubles = MOVES.iter().filter(|a| MOVES.iter().filter(|b| (a.0, a.1) == (b.0, b.1)).count() > 1);
        assert_eq!(doubles.count(), 0, "a move stands twice in the table");
    }

    #[test]
    fn money_that_arrives_is_credited_from_exactly_five_states() {
        let payable: Vec<OrderState> = OrderState::ALL.into_iter().filter(|s| is_payable(*s)).collect();
        assert_eq!(payable, [Created, Pending, Failed, Expired, Cancelled]);
        for state in OrderState::ALL {
            assert_eq!(
                is_open(state),
                may_move(state, Cancelled, By::Itself),
                "{state:?}: only what is open is cancelled"
            );
            if is_decidable(state) {
                assert!(may_move(state, Credited, By::Operator), "{state:?}");
            }
        }
    }
}
