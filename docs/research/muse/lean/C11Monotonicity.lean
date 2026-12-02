/-
  C11 Layer 1: abstract monotonicity of certificate reuse.
  Core Lean 4 only (no Mathlib). See C11_LEAN_PREP.md for
  the scope statement: this file proves the REUSE STEP
  sound for fixed derivations. It does not prove the
  solver sound.

  A `Deriv` is always for one fixed claim direction
  (proof or disproof); the two directions are separate
  derivations and are never mixed (Theorem T3), so the
  direction is not carried in the type.

  Child collections use a mutual inductive `DList`
  instead of `List Deriv`, so structural recursion and
  induction go through the mutual recursor `Deriv.rec`.
-/

/-- Graph-node identifiers. -/
abbrev Gid := Nat

/-- Ancestor sets, represented as lists (set semantics via
membership). -/
abbrev Anc := List Gid

/-- List inclusion: every element of `A` occurs in `B`. -/
def SubL (A B : Anc) : Prop := ∀ x, x ∈ A → x ∈ B

theorem subL_refl (A : Anc) : SubL A A := fun _ h => h

theorem subL_trans {A B C : Anc} (h1 : SubL A B) (h2 : SubL B C) :
    SubL A C := fun x h => h2 x (h1 x h)

mutual
/-- A fixed derivation (unfolded arena derivation).
`genuine` is a path-independent terminal; `rep g` is a
repetition leaf claiming ancestor `g`; `any` / `all` are
the two combination kinds induced by (node kind,
direction). -/
inductive Deriv where
  | genuine : Deriv
  | rep : Gid → Deriv
  | any : DList → Deriv
  | all : DList → Deriv

/-- Child lists of a derivation. -/
inductive DList where
  | nil : DList
  | cons : Deriv → DList → DList
end

mutual
/-- Validity of a FIXED derivation relative to an
ancestor set. A property of the derivation, not of any
position. -/
def Valid : Deriv → Anc → Prop
  | .genuine, _ => True
  | .rep g, A => g ∈ A
  | .any ds, A => ValidAny ds A
  | .all ds, A => ValidAll ds A

/-- Validity of an `any` child list: some child valid. -/
def ValidAny : DList → Anc → Prop
  | .nil, _ => False
  | .cons d ds, A => Valid d A ∨ ValidAny ds A

/-- Validity of an `all` child list: every child valid. -/
def ValidAll : DList → Anc → Prop
  | .nil, _ => True
  | .cons d ds, A => Valid d A ∧ ValidAll ds A
end

/-- **Theorem T1 (monotonicity of validity).** A
derivation valid under ancestors `A` stays valid under
any superset `B`. The repetition leaf is the only case
using the subset hypothesis — exactly where the solver's
soundness burden sits. -/
theorem valid_mono {d : Deriv} {A B : Anc}
    (h : Valid d A) (hsub : SubL A B) : Valid d B := by
  induction d using Deriv.rec
    (motive_2 := fun ds => (ValidAny ds A → ValidAny ds B) ∧
      (ValidAll ds A → ValidAll ds B)) with
  | genuine => trivial
  | rep g => exact hsub g h
  | any ds ih => exact ih.1 h
  | all ds ih => exact ih.2 h
  | nil => exact ⟨fun h => h, fun h => h⟩
  | cons d ds ihd ihs =>
      exact ⟨fun h => Or.elim h
                (fun hv => Or.inl (ihd hv))
                (fun hv => Or.inr (ihs.1 hv)),
             fun h => ⟨ihd h.1, ihs.2 h.2⟩⟩

/-- Monotonicity of the `any` list predicate (companion
of T1 for child lists). -/
theorem validAny_mono {ds : DList} {A B : Anc}
    (h : ValidAny ds A) (hsub : SubL A B) : ValidAny ds B := by
  induction ds using DList.rec
    (motive_1 := fun _ => True) with
  | genuine => trivial
  | rep _ => trivial
  | any _ _ => trivial
  | all _ _ => trivial
  | nil => exact h
  | cons d ds _ ihs =>
      exact Or.elim h
        (fun hv => Or.inl (valid_mono hv hsub))
        (fun hv => Or.inr (ihs hv))

/-- Monotonicity of the `all` list predicate. -/
theorem validAll_mono {ds : DList} {A B : Anc}
    (h : ValidAll ds A) (hsub : SubL A B) : ValidAll ds B := by
  induction ds using DList.rec
    (motive_1 := fun _ => True) with
  | genuine => trivial
  | rep _ => trivial
  | any _ _ => trivial
  | all _ _ => trivial
  | nil => exact h
  | cons d ds _ ihs =>
      exact ⟨valid_mono h.1 hsub, ihs h.2⟩

/-- Pairwise union of two Req families (for `all`). -/
def cross (xs ys : List Anc) : List Anc :=
  xs.flatMap (fun x => ys.map (fun y => x ++ y))

theorem mem_cross {x y : Anc} {xs ys : List Anc}
    (hx : x ∈ xs) (hy : y ∈ ys) : x ++ y ∈ cross xs ys := by
  rw [cross, List.mem_flatMap]
  exact ⟨x, hx, List.mem_map.mpr ⟨y, hy, rfl⟩⟩

mutual
/-- The family of sufficient ancestor sets of a
derivation (unminimized; minimization to an antichain
preserves the acceptance predicate `∃ S ∈ ·, SubL S A`
and is an implementation concern). -/
def reqL : Deriv → List Anc
  | .genuine => [[]]
  | .rep g => [[g]]
  | .any ds => reqAny ds
  | .all ds => reqAll ds

/-- Req family of an `any` list: union of the children's
families. -/
def reqAny : DList → List Anc
  | .nil => []
  | .cons d ds => reqL d ++ reqAny ds

/-- Req family of an `all` list: cross-union — one set
per child, unioned. The empty list needs the empty set
(vacuous validity). -/
def reqAll : DList → List Anc
  | .nil => [[]]
  | .cons d ds => cross (reqL d) (reqAll ds)
end

/-- Soundness of Req: every listed set is sufficient —
it makes the derivation valid. The `all` case uses T1:
a child valid under its own set stays valid under the
union. -/
theorem req_sound : ∀ (d : Deriv) (S : Anc),
    S ∈ reqL d → Valid d S := by
  intro d
  induction d using Deriv.rec
    (motive_2 := fun ds =>
      (∀ S, S ∈ reqAny ds → ValidAny ds S) ∧
      (∀ S, S ∈ reqAll ds → ValidAll ds S)) with
  | genuine =>
      intro S _
      trivial
  | rep g =>
      intro S hS
      simp only [reqL, List.mem_singleton] at hS
      subst hS
      exact List.mem_singleton_self g
  | any ds ih =>
      intro S hS
      exact ih.1 S hS
  | all ds ih =>
      intro S hS
      exact ih.2 S hS
  | nil =>
      constructor
      · intro S hS
        simp [reqAny] at hS
      · intro S hS
        simp [reqAll] at hS
        trivial
  | cons d ds ihd ihs =>
      constructor
      · intro S hS
        simp [reqAny, List.mem_append] at hS
        cases hS with
        | inl hx => exact Or.inl (ihd _ hx)
        | inr hx => exact Or.inr (ihs.1 S hx)
      · intro S hS
        simp only [reqAll, cross, List.mem_flatMap,
          List.mem_map] at hS
        obtain ⟨x, hx, y, hy, rfl⟩ := hS
        constructor
        · exact valid_mono (ihd _ hx)
            (fun z hz => List.mem_append.mpr (Or.inl hz))
        · exact validAll_mono (ihs.2 _ hy)
            (fun z hz => List.mem_append.mpr (Or.inr hz))

/-- Completeness of Req: every sufficient ancestor set
contains a listed Req set. -/
theorem req_complete : ∀ (d : Deriv) (A : Anc),
    Valid d A → ∃ S ∈ reqL d, SubL S A := by
  intro d
  induction d using Deriv.rec
    (motive_2 := fun ds =>
      (∀ A, ValidAny ds A → ∃ S ∈ reqAny ds, SubL S A) ∧
      (∀ A, ValidAll ds A → ∃ S ∈ reqAll ds, SubL S A)) with
  | genuine =>
      intro A _
      exact ⟨[], by simp [reqL], fun _ hx => by simp at hx⟩
  | rep g =>
      intro A h
      exact ⟨[g], by simp [reqL], fun x hx => by
        simp at hx; exact hx ▸ h⟩
  | any ds ih =>
      intro A h
      exact ih.1 A h
  | all ds ih =>
      intro A h
      exact ih.2 A h
  | nil =>
      constructor
      · intro A h
        exact h.elim
      · intro A _
        exact ⟨[], by simp [reqAll], fun _ hx => by simp at hx⟩
  | cons d ds ihd ihs =>
      constructor
      · intro A h
        cases h with
        | inl hv =>
            obtain ⟨S, hS, hsub⟩ := ihd _ hv
            refine ⟨S, ?_, hsub⟩
            simp only [reqAny, List.mem_append]
            exact Or.inl hS
        | inr hv =>
            obtain ⟨S, hS, hsub⟩ := ihs.1 A hv
            refine ⟨S, ?_, hsub⟩
            simp only [reqAny, List.mem_append]
            exact Or.inr hS
      · intro A h
        obtain ⟨S1, hS1, hsub1⟩ := ihd _ h.1
        obtain ⟨S2, hS2, hsub2⟩ := ihs.2 A h.2
        refine ⟨S1 ++ S2, ?_, ?_⟩
        · simp only [reqAll]
          exact mem_cross hS1 hS2
        · intro z hz
          simp only [List.mem_append] at hz
          cases hz with
          | inl hz => exact hsub1 z hz
          | inr hz => exact hsub2 z hz

/-- **Theorem T2 (abstract form).** Validity of a fixed
derivation under `A` is exactly acceptance by its Req
family. -/
theorem req_iff {d : Deriv} {A : Anc} :
    Valid d A ↔ ∃ S ∈ reqL d, SubL S A :=
  ⟨fun h => req_complete _ _ h, fun ⟨_S, hS, hsub⟩ =>
    valid_mono (req_sound _ _ hS) hsub⟩

/-- Acceptance is monotone in the context — the form in
which T1/T2 are consumed by the solver's reuse test. -/
theorem accept_mono {d : Deriv} {A B : Anc}
    (h : ∃ S ∈ reqL d, SubL S A) (hsub : SubL A B) :
    ∃ S ∈ reqL d, SubL S B :=
  let ⟨S, hS, hSA⟩ := h
  ⟨S, hS, subL_trans hSA hsub⟩

-- Axiom audit: the theorems above must rest only on
-- Lean's standard axioms (propext, Classical.choice,
-- Quot.sound) — no `sorry`, no custom axioms.
#print axioms valid_mono
#print axioms req_iff
#print axioms accept_mono

/- ## Antichain minimization (formalization sequence, item 1)

The solver stores each Req family minimized to an
antichain. This section proves that minimization
preserves the acceptance predicate exactly — in both
directions — for an arbitrary family of ancestor sets.
`minL` is a specification-level minimizer (it keeps a
⊆-minimal representative below every element); the
Rust `minimize` additionally caps the family size,
which degrades acceptance in the safe direction only
(fewer acceptances, covered by req_sound). -/

-- Classical decidability for the specification-level
-- minimizer below (its conditions are propositions
-- without computable decision procedures).
open Classical

/-- Remove every set that is a superset of `S`. -/
noncomputable def dropSup (S : Anc) : List Anc → List Anc
  | [] => []
  | T :: ts => if SubL S T then dropSup S ts else T :: dropSup S ts

theorem mem_dropSup_of {S T : Anc} {ts : List Anc}
    (h : T ∈ dropSup S ts) : T ∈ ts ∧ ¬ SubL S T := by
  induction ts generalizing T with
  | nil => simp [dropSup] at h
  | cons u ts ih =>
      by_cases hc : SubL S u
      · simp only [dropSup, if_pos hc] at h
        obtain ⟨h1, h2⟩ := ih h
        exact ⟨List.mem_cons.mpr (Or.inr h1), h2⟩
      · simp only [dropSup, if_neg hc] at h
        cases List.mem_cons.mp h with
        | inl hT =>
            subst hT
            exact ⟨List.mem_cons.mpr (Or.inl rfl), hc⟩
        | inr hT =>
            obtain ⟨h1, h2⟩ := ih hT
            exact ⟨List.mem_cons.mpr (Or.inr h1), h2⟩

theorem mem_dropSup {S T : Anc} {ts : List Anc}
    (h : T ∈ ts) (hn : ¬ SubL S T) : T ∈ dropSup S ts := by
  induction ts with
  | nil => simp at h
  | cons u ts ih =>
      by_cases hc : SubL S u
      · simp only [dropSup, if_pos hc]
        cases List.mem_cons.mp h with
        | inl hT => exact absurd (hT ▸ hc) hn
        | inr hT => exact ih hT
      · simp only [dropSup, if_neg hc]
        cases List.mem_cons.mp h with
        | inl hT =>
            subst hT
            exact List.mem_cons.mpr (Or.inl rfl)
        | inr hT => exact List.mem_cons.mpr (Or.inr (ih hT))

/-- Minimization to ⊆-minimal representatives: scan
from the right; a set is kept only if no already-kept
set is below it, and keeping it drops its supersets. -/
noncomputable def minL : List Anc → List Anc
  | [] => []
  | S :: ss =>
      if (∃ T ∈ minL ss, SubL T S) then minL ss
      else S :: dropSup S (minL ss)

/-- Every element of the minimized family was in the
original family. -/
theorem minL_subset : ∀ {ss : List Anc} {T : Anc},
    T ∈ minL ss → T ∈ ss := by
  intro ss
  induction ss with
  | nil => intro T h; simp [minL] at h
  | cons S ss ih =>
      intro T h
      by_cases hc : ∃ U ∈ minL ss, SubL U S
      · simp only [minL, if_pos hc] at h
        exact List.mem_cons.mpr (Or.inr (ih h))
      · simp only [minL, if_neg hc] at h
        cases List.mem_cons.mp h with
        | inl hT =>
            subst hT
            exact List.mem_cons.mpr (Or.inl rfl)
        | inr hT =>
            exact List.mem_cons.mpr
              (Or.inr (ih (mem_dropSup_of hT).1))

/-- Every element of the original family has a kept
representative below it. -/
theorem minL_covers : ∀ {ss : List Anc} {S : Anc},
    S ∈ ss → ∃ T ∈ minL ss, SubL T S := by
  intro ss
  induction ss with
  | nil => intro S h; simp at h
  | cons S ss ih =>
      intro x hx
      by_cases hc : ∃ U ∈ minL ss, SubL U S
      · have hdef : minL (S :: ss) = minL ss := by
          simp only [minL, if_pos hc]
        cases List.mem_cons.mp hx with
        | inl hxS =>
            refine ⟨hc.choose, ?_, ?_⟩
            · rw [hdef]; exact hc.choose_spec.1
            · rw [hxS]; exact hc.choose_spec.2
        | inr hxS =>
            obtain ⟨T, hT, hsub⟩ := ih hxS
            refine ⟨T, ?_, hsub⟩
            rw [hdef]; exact hT
      · have hdef : minL (S :: ss) = S :: dropSup S (minL ss) := by
          simp only [minL, if_neg hc]
        cases List.mem_cons.mp hx with
        | inl hxS =>
            refine ⟨S, ?_, ?_⟩
            · rw [hdef]; exact List.mem_cons.mpr (Or.inl rfl)
            · rw [hxS]; exact subL_refl S
        | inr hxS =>
            obtain ⟨T, hT, hsub⟩ := ih hxS
            by_cases hST : SubL S T
            · refine ⟨S, ?_, subL_trans hST hsub⟩
              rw [hdef]; exact List.mem_cons.mpr (Or.inl rfl)
            · refine ⟨T, ?_, hsub⟩
              rw [hdef]
              exact List.mem_cons.mpr (Or.inr (mem_dropSup hT hST))

/-- Acceptance by a family of ancestor sets. -/
def Accept (ss : List Anc) (A : Anc) : Prop :=
  ∃ S ∈ ss, SubL S A

/-- **Minimization preserves acceptance** (both
directions). -/
theorem accept_minL {ss : List Anc} {A : Anc} :
    Accept (minL ss) A ↔ Accept ss A := by
  constructor
  · rintro ⟨S, hS, hsub⟩
    exact ⟨S, minL_subset hS, hsub⟩
  · rintro ⟨S, hS, hsub⟩
    obtain ⟨T, hT, hTS⟩ := minL_covers hS
    exact ⟨T, hT, subL_trans hTS hsub⟩

/-- Acceptance by the minimized Req family of a
derivation is exactly validity (T2 after
minimization). -/
theorem accept_minL_req {d : Deriv} {A : Anc} :
    Accept (minL (reqL d)) A ↔ Valid d A := by
  constructor
  · intro h
    obtain ⟨S, hS, hsub⟩ := accept_minL.mp h
    exact valid_mono (req_sound _ _ hS) hsub
  · intro h
    exact accept_minL.mpr (req_complete _ _ h)

#print axioms accept_minL
#print axioms accept_minL_req
