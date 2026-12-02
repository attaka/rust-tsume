# C11 Lean 4 Formalization Preparation (2026-12-02)

Purpose: organize the definitions of Cycle 11 to the granularity at
which they can be formalized in Lean 4, in two layers. Layer 1 is an
ABSTRACT monotonicity theorem about certificate reuse — it mentions
no shogi, no solver, no arena. Layer 2 is the bridge that WOULD be
needed to connect Layer 1 to the game-graph semantics; it is a
roadmap with explicit gaps, not a proof. Formalizing Layer 1 alone
does NOT prove the solver sound, and nothing here claims that.

## Layer 1: abstract certificate reuse (formalizable now)

STATUS (2026-12-02): FORMALIZED AND MACHINE-CHECKED.
`docs/research/muse/lean/C11Monotonicity.lean` (core Lean
4.24, no Mathlib) compiles clean and proves, with no
`sorry`: valid_mono (T1, no axioms), validAny_mono /
validAll_mono, req_sound, req_complete, req_iff (T2;
axioms: propext, Quot.sound only), accept_mono (no
axioms). Deviations from the sketch below, forced by the
checker and recorded honestly: child lists use a mutual
inductive `DList` instead of `List Deriv` (nested
inductives defeat structural recursion/induction);
ancestor sets are `List Gid` with membership semantics
instead of `Finset` (no Mathlib); the Req family is the
UNMINIMIZED sufficient family (minimization preserves
the acceptance predicate and stays an implementation
concern). The discharge wrapper (reqAt) is stated below
but not yet formalized — the one remaining Layer 1 gap.

### Types

```lean
-- Graph-node identifiers, abstracted to a finite type.
abbrev Gid := ℕ   -- or a Fintype parameter

-- Claim direction. Proof and disproof are kept apart throughout
-- (Theorem T3): no definition below ever mixes the two.
inductive Dir | pn | dn

-- A derivation is a finite tree. Internal nodes carry the
-- combination kind induced by (node kind, direction); leaves are
-- either genuine terminals or repetition leaves claiming one
-- ancestor gid. This is the UNFOLDED form of an arena derivation;
-- the DAG form is Layer 2 business.
inductive Deriv : Dir → Type
  | genuine : (w : Dir) → Deriv w
  | rep     : (w : Dir) → Gid → Deriv w
  | any     : (w : Dir) → List (Deriv w) → Deriv w   -- (Or,pn)|(And,dn)
  | all     : (w : Dir) → List (Deriv w) → Deriv w   -- (And,pn)|(Or,dn)
```

### Validity of a FIXED derivation relative to an ancestor set

Validity is a property of one derivation and one set of ancestors
assumed present above it. It says nothing about the position's
game value — that separation is the point (see the C11_THEORY
addendum: fixed derivation vs position truth).

```lean
-- Ancestor sets are finite sets of gids.
abbrev Anc := Finset Gid

def Valid : (w : Dir) → Deriv w → Anc → Prop
  | _, .genuine _,  _ => True
  | _, .rep _ g,    A => g ∈ A
  | w, .any _ ds,   A => ∃ d ∈ ds, Valid w d A
  | w, .all _ ds,   A => ∀ d ∈ ds, Valid w d A
```

### The monotonicity theorem (the whole of Layer 1)

```lean
theorem valid_mono {w : Dir} {d : Deriv w} {A B : Anc}
    (h : Valid w d A) (hsub : A ⊆ B) : Valid w d B := by
  induction d with
  | genuine _      => trivial
  | rep _ g        => exact hsub h          -- the ONLY interesting leaf
  | any _ ds ih    => obtain ⟨d, hd, hv⟩ := h; exact ⟨d, hd, ih d hd hv⟩
  | all _ ds ih    => exact fun d hd => ih d hd (h d hd)
```

This is T1 restated: a certificate valid under ancestors `A` stays
valid under any superset `B`. The proof is a structural induction;
the repetition leaf is the only case using the subset hypothesis,
which mirrors exactly where the solver's soundness burden sits.

### Req sets and the acceptance form of T2

For a fixed derivation, define the family of MINIMAL ancestor sets
that make it valid, as an antichain in the Boolean lattice:

```lean
-- req d = antichain of minimal sufficient ancestor sets.
def req : (w : Dir) → Deriv w → Finset (Finset Gid)
  | _, .genuine _  => {∅}
  | _, .rep _ g    => {{g}}
  | w, .any _ ds   => minimize (⋃ d ∈ ds, req w d)
  | w, .all _ ds   => minimize (crossUnion (ds.map (req w)))  -- one set per child, unioned
```

Theorems to state (proofs are inductions using `valid_mono` and the
defining property of `minimize`, which only removes supersets):

```lean
-- Soundness of Req: every listed set suffices.
theorem req_sound {w} {d : Deriv w} {S : Anc} (hS : S ∈ req w d) :
    Valid w d S
-- Exactness of Req: every sufficient set contains a listed one.
-- Together: Valid w d A ↔ ∃ S ∈ req w d, S ⊆ A   (T2, abstract form)
theorem req_exact {w} {d : Deriv w} {A : Anc} :
    Valid w d A ↔ ∃ S ∈ req w d, S ⊆ A
-- Acceptance is monotone in the context (corollary of req_exact).
theorem accept_mono {R : Finset (Finset Gid)} {A B : Anc}
    (h : ∃ S ∈ R, S ⊆ A) (hsub : A ⊆ B) : ∃ S ∈ R, S ⊆ B
```

Note what is NOT here: no statement that a derivation EXISTS for a
position, no statement about pn/dn VALUES of a solver, no budget,
no thresholds. Layer 1 certifies the reuse step only.

### Discharge (internal ancestors)

In the arena, an entry's Req is computed with its own gid
discharged, because the entry itself is an internal ancestor of
everything below it. In the tree formalization this is a wrapper,
not part of `req`:

```lean
-- When derivation d is embedded as the subtree of entry g,
-- requirements equal to g are discharged by g itself.
def reqAt (w : Dir) (g : Gid) (d : Deriv w) : Finset (Finset Gid) :=
  minimize ((req w d).image (fun S => S.erase g))
```

`Valid` for the embedded form: `Valid w d (A ∪ {g}) ↔ ∃ S ∈ reqAt w g d, S ⊆ A`
follows from `req_exact` and `Finset.erase` subset lemmas. This is
the formal content of the discharge step in `dag_certify`.

## Layer 2: bridge to the game-graph semantics (roadmap, NOT proven)

To connect Layer 1 to the solver, the following would each need
their own formalization; they are listed so the gap is explicit:

1. **Extraction**: a function from arena state (entries, links,
   masks) to `Deriv` trees, with a lemma that certification
   (`cert_rec` / `dag_certify`) accepts entry `i` for direction `w`
   iff `Valid w (extract i) sig(i)` holds. The DAG fixpoint version
   additionally needs: the least fixpoint over the arena DAG
   computes the same antichains as `req` on the unfolded tree
   (the capped version computes an UNDER-approximation — the
   formal statement is `req_capped ⊆ req` set-wise, which is the
   sound direction, cf. Theorem B's one-sided capped form).
2. **Genuineness of base cases**: a `genuine` leaf in the graph
   model is a mate leaf or a childless node; connecting THAT to
   real shogi mate is the board layer's business (existing
   `check_proof_for` territory) and is outside the graph model.
3. **Bridge theorem (the actual soundness claim)**: if the root's
   extracted derivation is `Valid` under the empty ancestor set,
   then the root's game value (retrograde solution of the AND/OR
   graph, repetition = attacker failure) agrees with the claim.
   This is a statement about the graph game, provable by induction
   on the derivation for the mate direction and by a strategy /
   region argument for the disproof direction — it is the
   formalization of what `reference_solve` computes, and it is
   NOT implied by Layer 1.
4. **Solver invariant**: verdicts are read only after certification
   reaches a fixpoint (the `solve_root` loop) — a program-level
   invariant, formalizable only against a model of the solver
   loop; in practice this stays an audited code invariant, with
   the differential testing against `reference_solve` as the
   empirical counterpart.

## Scope statement (binding for all reporting)

- Layer 1 monotonicity: a small, complete, provable theorem about
  reusing FIXED derivations under larger ancestor sets.
- Layer 2 items 1–4: unproven. The solver's soundness today rests
  on the certification architecture plus differential testing
  (Cycles 3–11), i.e. experimental evidence, NOT on Layer 1.
- Any future claim of the form "Lean proves the solver sound"
  requires all of Layer 2 and is explicitly not made here.

## Status update (2026-12-02, after the independent review of 9b1a3c9f)

Implemented in `lean/C11Monotonicity.lean` (compiles
clean, core Lean 4.24, no Mathlib): T1 (`valid_mono`,
zero axioms), T2 (`req_sound` + `req_complete` =
`req_iff`; propext/Quot.sound only), `accept_mono`.

Agreed formalization sequence (reviewer's order):
1. **Antichain minimization preserves acceptance —
   DONE.** `minL` / `dropSup` with `minL_subset` and
   `minL_covers`, giving `accept_minL`
   (`Accept (minL ss) A ↔ Accept ss A`) and
   `accept_minL_req` (minimized Req acceptance =
   validity). Axioms: propext, Classical.choice,
   Quot.sound — no sorryAx. `minL` is a
   specification-level minimizer; the Rust `minimize`
   also caps family size, which only removes
   acceptances (safe direction, via req_sound).
2. Discharge soundness (reqAt) — next; still the
   Layer 1 gap noted above.
3. Proof/Disproof separation by types.
4. Capped fixpoint soundness.
5. Fixed-derivation vs mutable-arena correspondence
   (the bridge; see REVIEW_RESPONSE_C11.md P2 for the
   Rust-side invalidation audit that this must match).
6. Soundness against the game-graph semantics.

Items 2–6 remain unproven. Nothing here upgrades
Layer 1 to a solver soundness claim.
