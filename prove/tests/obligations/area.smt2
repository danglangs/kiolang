; Vacuity 13:1 `#[requires(s != Shape::Dot)]
#[ensures(result >= 0)]
fn area(s: Shape) -> Int {
    match s {
        Shape::Dot => 0,
        Shape::Square(n) => if n < 0 { 0 } else { n },
        Shape::Rect(w, h) => { if w < 0 || h < 0 { return 0; } w.min(h) }
    }
}` []
(set-logic QF_UFDTLIA)
(set-option :produce-unsat-cores true)
(declare-datatypes ((T0 0)) (((c0) (c1 (s0 Int)) (c2 (s1 Int) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Bool (= v0 c0))
(define-fun v2 () Bool (not v1))
(assert (! v2 :named n0))
(check-sat)

; Ensures(0) 14:1 `#[ensures(result >= 0)]` []
(set-logic QF_UFDTLIA)
(declare-datatypes ((T0 0)) (((c0) (c1 (s0 Int)) (c2 (s1 Int) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () Bool (= v0 c0))
(define-fun v2 () Bool (not v1))
(define-fun v3 () Bool ((_ is c0) v0))
(define-fun v4 () Bool (not v3))
(define-fun v5 () Bool ((_ is c1) v0))
(define-fun v6 () Int (s0 v0))
(define-fun v7 () Bool (and v4 v5))
(define-fun v8 () Bool (not v5))
(define-fun v9 () Bool (and v4 v8))
(define-fun v10 () Bool (< v6 0))
(define-fun v11 () Int (ite v10 0 v6))
(define-fun v12 () Bool ((_ is c2) v0))
(define-fun v13 () Int (s1 v0))
(define-fun v14 () Int (s2 v0))
(define-fun v15 () Bool (and v9 v12))
(define-fun v16 () Bool (< v13 0))
(define-fun v17 () Bool (< v14 0))
(define-fun v18 () Bool (or v16 v17))
(define-fun v19 () Bool (not v18))
(define-fun v20 () Bool (and v15 v18))
(define-fun v21 () Bool (and v15 v19))
(define-fun v22 () Int (ite (<= v13 v14) v13 v14))
(define-fun v23 () Bool (or v3 v7 v21))
(define-fun v24 () Int (ite v7 v11 v22))
(define-fun v25 () Int (ite v3 0 v24))
(define-fun v26 () Bool (or v20 v23))
(define-fun v27 () Int (ite v20 0 v25))
(define-fun v28 () Bool (>= v27 0))
(assert v2)
(assert (=> v7 (<= (- 9223372036854775808) v6 9223372036854775807)))
(assert (=> v15 (<= (- 9223372036854775808) v13 9223372036854775807)))
(assert (=> v15 (<= (- 9223372036854775808) v14 9223372036854775807)))
(assert v26)
(assert (not v28))
(check-sat)

