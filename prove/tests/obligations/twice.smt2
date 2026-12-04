; Vacuity 42:1 `#[requires(double(n) > 0)]
#[ensures(result > 1)]
fn twice(n: Int) -> Int { n * 2 }` [Unfold { function: "double" }]
(set-logic QF_UFDTLIA)
(set-option :produce-unsat-cores true)
(declare-const v0 Int)
(define-fun v1 () Int (* v0 2))
(define-fun v2 () Bool (> v1 0))
(assert (<= (- 9223372036854775808) v0 9223372036854775807))
(assert (! v2 :named n0))
(check-sat)

; ClauseStop { requires: true, index: 0 } 7:30 `*` [Unfold { function: "double" }]
(set-logic QF_UFDTLIA)
(declare-const v0 Int)
(define-fun v1 () Int (* v0 2))
(assert (<= (- 9223372036854775808) v0 9223372036854775807))
(assert (not (<= (- 9223372036854775808) v1 9223372036854775807)))
(check-sat)

; NoStop 44:29 `*` [Unfold { function: "double" }]
(set-logic QF_UFDTLIA)
(declare-const v0 Int)
(define-fun v1 () Int (* v0 2))
(define-fun v2 () Bool (> v1 0))
(assert (<= (- 9223372036854775808) v0 9223372036854775807))
(assert v2)
(assert (not (<= (- 9223372036854775808) v1 9223372036854775807)))
(check-sat)

; Ensures(0) 43:1 `#[ensures(result > 1)]` [Unfold { function: "double" }]
(set-logic QF_UFDTLIA)
(declare-const v0 Int)
(define-fun v1 () Int (* v0 2))
(define-fun v2 () Bool (> v1 0))
(define-fun v3 () Bool (> v1 1))
(assert (<= (- 9223372036854775808) v0 9223372036854775807))
(assert v2)
(assert (<= (- 9223372036854775808) v1 9223372036854775807))
(assert (not v3))
(check-sat)

