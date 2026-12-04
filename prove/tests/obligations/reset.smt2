; Vacuity 38:1 `#[requires(j.name.len() > 0)]
#[ensures(result.name == j.name && result.name.len() > 0)]
fn reset(j: Job) -> Job { Job { id: j.id, name: j.name, tries: 0 } }` []
(set-logic ALL)
(set-option :produce-unsat-cores true)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () String (s1 v0))
(define-fun v2 () Int (str.len v1))
(define-fun v3 () Bool (> v2 0))
(assert (str.in_re v1 (re.* (re.union (re.range (str.from_code 0) (str.from_code 127)) (re.++ (re.range (str.from_code 194) (str.from_code 223)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 224) (str.from_code 224)) (re.range (str.from_code 160) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 225) (str.from_code 236)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 237) (str.from_code 237)) (re.range (str.from_code 128) (str.from_code 159)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 238) (str.from_code 239)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 240) (str.from_code 240)) (re.range (str.from_code 144) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 241) (str.from_code 243)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 244) (str.from_code 244)) (re.range (str.from_code 128) (str.from_code 143)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)))))))
(assert (<= 0 v2 9223372036854775807))
(assert (< v2 1152921504606846976))
(assert (! v3 :named n0))
(check-sat)

; Ensures(0) 39:1 `#[ensures(result.name == j.name && result.name.len() > 0)]` []
(set-logic ALL)
(declare-datatypes ((T0 0)) (((c0 (s0 Int) (s1 String) (s2 Int)))))
(declare-const v0 T0)
(define-fun v1 () String (s1 v0))
(define-fun v2 () Int (str.len v1))
(define-fun v3 () Bool (> v2 0))
(define-fun v4 () Int (s0 v0))
(define-fun v5 () Bool (= v1 v1))
(define-fun v6 () Bool (and v5 v3))
(assert (str.in_re v1 (re.* (re.union (re.range (str.from_code 0) (str.from_code 127)) (re.++ (re.range (str.from_code 194) (str.from_code 223)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 224) (str.from_code 224)) (re.range (str.from_code 160) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 225) (str.from_code 236)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 237) (str.from_code 237)) (re.range (str.from_code 128) (str.from_code 159)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 238) (str.from_code 239)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 240) (str.from_code 240)) (re.range (str.from_code 144) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 241) (str.from_code 243)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191))) (re.++ (re.range (str.from_code 244) (str.from_code 244)) (re.range (str.from_code 128) (str.from_code 143)) (re.range (str.from_code 128) (str.from_code 191)) (re.range (str.from_code 128) (str.from_code 191)))))))
(assert (<= 0 v2 9223372036854775807))
(assert (< v2 1152921504606846976))
(assert v3)
(assert (<= (- 9223372036854775808) v4 9223372036854775807))
(assert (not v6))
(check-sat)

