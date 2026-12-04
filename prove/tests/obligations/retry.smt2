; Vacuity 30:1 `#[requires(ok(j))]
#[ensures(result.id == j.id && result.tries == j.tries + 1)]
fn retry(j: Job) -> Job {
    let mut k = j;
    k.tries += 1;
    k
}` [Unfold { function: "ok" }]
(set-logic ALL)
(set-option :produce-unsat-cores true)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Int (s2 v0))
(define-fun v2 () Bool (>= v1 0))
(define-fun v3 () Bool (<= v1 10))
(define-fun v4 () Bool (and v2 v3))
(assert (<= (- 9223372036854775808) v1 9223372036854775807))
(assert (! v4 :named n0))
(check-sat)

; NoStop 34:5 `k.tries += 1;` [Unfold { function: "ok" }]
(set-logic ALL)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Int (s2 v0))
(define-fun v2 () Bool (>= v1 0))
(define-fun v3 () Bool (<= v1 10))
(define-fun v4 () Bool (and v2 v3))
(define-fun v5 () Int (+ v1 1))
(assert (<= (- 9223372036854775808) v1 9223372036854775807))
(assert v4)
(assert (not (<= (- 9223372036854775808) v5 9223372036854775807)))
(check-sat)

; ClauseStop { requires: false, index: 0 } 31:56 `+` [Unfold { function: "ok" }]
(set-logic ALL)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Int (s2 v0))
(define-fun v2 () Bool (>= v1 0))
(define-fun v3 () Bool (<= v1 10))
(define-fun v4 () Bool (and v2 v3))
(define-fun v5 () Int (+ v1 1))
(define-fun v6 () Int (s0 v0))
(define-fun v7 () Bool (= v6 v6))
(assert (<= (- 9223372036854775808) v1 9223372036854775807))
(assert v4)
(assert (<= (- 9223372036854775808) v5 9223372036854775807))
(assert (<= (- 9223372036854775808) v6 9223372036854775807))
(assert v7)
(assert (not (<= (- 9223372036854775808) v5 9223372036854775807)))
(check-sat)

; Ensures(0) 31:1 `#[ensures(result.id == j.id && result.tries == j.tries + 1)]` [Unfold { function: "ok" }]
(set-logic ALL)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Int (s2 v0))
(define-fun v2 () Bool (>= v1 0))
(define-fun v3 () Bool (<= v1 10))
(define-fun v4 () Bool (and v2 v3))
(define-fun v5 () Int (+ v1 1))
(define-fun v6 () Int (s0 v0))
(define-fun v7 () Bool (= v6 v6))
(define-fun v8 () Bool (= v5 v5))
(define-fun v9 () Bool (and v7 v8))
(assert (<= (- 9223372036854775808) v1 9223372036854775807))
(assert v4)
(assert (<= (- 9223372036854775808) v5 9223372036854775807))
(assert (<= (- 9223372036854775808) v6 9223372036854775807))
(assert (not v9))
(check-sat)

