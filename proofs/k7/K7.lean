/- K7 retirement and frame accounting, SPEC-v1. No external libraries. -/
import Init

set_option autoImplicit false
namespace K7

inductive Worker where | q | p
  deriving DecidableEq, Repr

structure Caller where
  worker : Worker
  epoch : Nat
  deriving DecidableEq, Repr

structure Life where
  epoch : Nat := 1
  live : Bool := false

inductive Slot where | a | b | reserve
  deriving DecidableEq, Repr

structure Page where
  generation : Nat := 0
  owner : Option Caller := none
  active : Option Nat := none
  deriving DecidableEq, Repr

structure Handle where
  slot : Slot
  generation : Nat
  deriving DecidableEq, Repr

structure Ticket where
  frame : Handle
  serial : Nat
  deriving DecidableEq, Repr

structure State where
  life : Worker → Life := fun _ => {}
  page : Slot → Page := fun _ => {}
  issued : Nat := 0

def initial : State := {}
def limit : Nat := 2

inductive Event where
  | admit (w : Worker)
  | revoke (c : Caller)
  | allocate (c : Caller) (i : Slot) (reserveAllowed : Bool)
  | release (c : Caller) (f : Handle)
  | pin (c : Caller) (f : Handle)
  | settle (t : Ticket)     -- trusted quiescence confirmation
  | idle                    -- also projection of rejection or unconfirmed timeout
  deriving DecidableEq, Repr

abbrev Current (s : State) (c : Caller) : Prop :=
  (s.life c.worker).epoch = c.epoch ∧ (s.life c.worker).live = true

abbrev Owns (s : State) (c : Caller) (f : Handle) : Prop :=
  Current s c ∧ (s.page f.slot).generation = f.generation ∧ (s.page f.slot).owner = some c

abbrev Pinned (s : State) (t : Ticket) : Prop :=
  (s.page t.frame.slot).generation = t.frame.generation ∧
  (s.page t.frame.slot).active = some t.serial

abbrev Free (p : Page) : Prop := p.owner = none ∧ p.active = none

def setAt {α β : Type} [DecidableEq α] (f : α → β) (i : α) (v : β) : α → β :=
  fun j => if j = i then v else f j

def retire (p : Page) (c : Caller) : Page :=
  if p.owner = some c then { p with owner := none } else p

/-- A single serialized boundary. Every failed guard leaves the whole state unchanged. -/
def step (s : State) : Event → State
  | .admit w =>
    if (s.life w).live = false ∧ (s.life w).epoch ≤ limit then
      { s with life := setAt s.life w { s.life w with live := true } }
    else s
  | .revoke c =>
    if Current s c then
      { s with life := setAt s.life c.worker ⟨c.epoch + 1, false⟩
               page := fun i => retire (s.page i) c }
    else s
  | .allocate c i reserved =>
    if Current s c ∧ Free (s.page i) ∧ (s.page i).generation < limit ∧
        (i ≠ .reserve ∨ reserved = true) then
      { s with page := setAt s.page i ⟨(s.page i).generation + 1, some c, none⟩ }
    else s
  | .release c f =>
    if Owns s c f then
      { s with page := setAt s.page f.slot { s.page f.slot with owner := none } }
    else s
  | .pin c f =>
    if Owns s c f ∧ (s.page f.slot).active = none ∧ s.issued < limit then
      { s with page := setAt s.page f.slot { s.page f.slot with active := some (s.issued+1) }
               issued := s.issued + 1 }
    else s
  | .settle t =>
    if Pinned s t then
      { s with page := setAt s.page t.frame.slot { s.page t.frame.slot with active := none } }
    else s
  | .idle => s

inductive Trace (start : State) : State → Prop where
  | here : Trace start start
  | thenStep {s : State} (prev : Trace start s) (e : Event) : Trace start (step s e)

variable {s u : State} {c : Caller} {f : Handle} {t : Ticket}

/- Actor retirement. A current caller has an exact incarnation, not just a name. -/

theorem epochStep (s : State) (w : Worker) (e : Event) :
    (s.life w).epoch ≤ ((step s e).life w).epoch := by
  cases e with
  | idle => exact Nat.le_refl _
  | revoke a =>
    simp only [step]
    split
    · rename_i h
      by_cases he : w = a.worker
      · subst w
        simp [setAt, h.1]
      · simp [setAt, he]
    · exact Nat.le_refl _
  | admit v =>
    simp only [step]
    split
    · by_cases he : w = v
      · subst w; simp [setAt]
      · simp [setAt, he]
    · exact Nat.le_refl _
  | _ => simp only [step]; split <;> exact Nat.le_refl _

theorem generationSafe (hc : Current s c) (tr : Trace (step s (.revoke c)) u) :
    c.epoch < (u.life c.worker).epoch ∧ ¬Current u c := by
  have newer : c.epoch < (u.life c.worker).epoch := by
    induction tr with
    | here =>
      simp only [step, if_pos hc, setAt, if_true]
      exact Nat.lt_succ_self _
    | thenStep _ e ih => exact Nat.lt_of_lt_of_le ih (epochStep _ _ e)
  exact ⟨newer, fun h => (Nat.ne_of_gt newer) h.1⟩

def OwnersLive (s : State) : Prop :=
  ∀ i c, (s.page i).owner = some c → Current s c

theorem ownersStep (h : OwnersLive s) (e : Event) : OwnersLive (step s e) := by
  intro i a own
  cases e with
  | idle => exact h i a own
  | admit w =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · have live := h i a own
      have ne : a.worker ≠ w := by
        intro same
        have on := live.2
        rw [same, guard.1] at on
        contradiction
      simp only [if_pos guard, Current, setAt, if_neg ne]
      exact live
    · rw [if_neg guard]; exact h i a own
  | revoke b =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · simp only [retire] at own
      split at own
      · contradiction
      · rename_i different
        have live := h i a own
        have ne : a.worker ≠ b.worker := by
          intro same
          have epochs : a.epoch = b.epoch := by rw [← live.1, same, guard.1]
          have eq : a = b := by cases a; cases b; simp_all
          exact different (eq ▸ own)
        simp only [if_pos guard, Current, setAt, if_neg ne]
        exact live
    · rw [if_neg guard]; exact h i a own
  | allocate b j reserved =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · rw [if_pos guard]
      simp only [setAt] at own
      split at own
      · have eq : b = a := Option.some.inj own
        subst a
        exact guard.1
      · exact h i a own
    · rw [if_neg guard]; exact h i a own
  | release b frame =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · rw [if_pos guard]
      simp only [setAt] at own
      split at own
      · contradiction
      · exact h i a own
    · rw [if_neg guard]; exact h i a own
  | pin b frame =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · rw [if_pos guard]
      by_cases same : i = frame.slot
      · subst i; simp only [setAt, if_true] at own; exact h _ a own
      · simp only [setAt, if_neg same] at own; exact h i a own
    · rw [if_neg guard]; exact h i a own
  | settle receipt =>
    simp only [step] at own ⊢
    split at own <;> rename_i guard
    · rw [if_pos guard]
      by_cases same : i = receipt.frame.slot
      · subst i; simp only [setAt, if_true] at own; exact h _ a own
      · simp only [setAt, if_neg same] at own; exact h i a own
    · rw [if_neg guard]; exact h i a own

/-- Local projection of an event. Only the exact ticket permits a detach.
    A pin on a different page can advance the shared high-water mark. -/
inductive Change (i : Slot) (e : Event) (p : Page) (n : Nat) : Page → Nat → Prop where
  | keep : Change i e p n p n
  | elsewhere : Change i e p n p (n+1)
  | fresh (a : Caller) (empty : Free p) :
      Change i e p n ⟨p.generation+1, some a, none⟩ n
  | dropOwner : Change i e p n { p with owner := none } n
  | attach (empty : p.active = none) :
      Change i e p n { p with active := some (n+1) } (n+1)
  | detach (k : Nat) (held : p.active = some k)
      (exactEvent : e = .settle ⟨⟨i, p.generation⟩, k⟩) :
      Change i e p n { p with active := none } n

theorem project (s : State) (e : Event) (i : Slot) :
    Change i e (s.page i) s.issued ((step s e).page i) (step s e).issued := by
  cases e with
  | idle => exact .keep
  | admit w => simp only [step]; split <;> exact .keep
  | revoke a =>
    simp only [step]
    split
    · simp only [retire]
      split
      · exact .dropOwner
      · exact .keep
    · exact .keep
  | allocate a j reserved =>
    simp only [step]
    split
    · rename_i guard
      by_cases same : i = j
      · subst i; simp only [setAt, if_true]; exact .fresh a guard.2.1
      · simp only [setAt, if_neg same]; exact .keep
    · exact .keep
  | release a f =>
    simp only [step]
    split
    · by_cases same : i = f.slot
      · subst i; simp only [setAt, if_true]; exact .dropOwner
      · simp only [setAt, if_neg same]; exact .keep
    · exact .keep
  | pin a f =>
    simp only [step]
    split
    · rename_i guard
      by_cases same : i = f.slot
      · subst i; simp only [setAt, if_true]; exact .attach guard.2.1
      · simp only [setAt, if_neg same]; exact .elsewhere
    · exact .keep
  | settle ticket =>
    simp only [step]
    split
    · rename_i guard
      by_cases same : i = ticket.frame.slot
      · subst i
        simp only [setAt, if_true]
        apply Change.detach ticket.serial guard.2
        rw [guard.1]
      · simp only [setAt, if_neg same]; exact .keep
    · exact .keep

def Retired (s : State) (f : Handle) : Prop :=
  f.generation < (s.page f.slot).generation ∨
  (f.generation = (s.page f.slot).generation ∧ (s.page f.slot).owner = none)

theorem releaseRetires (h : Owns s c f) : Retired (step s (.release c f)) f := by
  simp only [step, if_pos h, Retired, setAt, if_true]
  exact Or.inr ⟨h.2.1.symm, trivial⟩

theorem revokeRetires (h : Owns s c f) : Retired (step s (.revoke c)) f := by
  simp only [step, if_pos h.1, Retired, retire, if_pos h.2.2]
  exact Or.inr ⟨h.2.1.symm, trivial⟩

theorem retiredStep (h : Retired s f) (e : Event) : Retired (step s e) f := by
  have localChange := project s e f.slot
  unfold Retired at h ⊢
  generalize (step s e).page f.slot = p' at localChange ⊢
  generalize (step s e).issued = n' at localChange
  cases localChange with
  | fresh => exact Or.inl (Nat.lt_succ_of_le (h.elim Nat.le_of_lt (fun q => Nat.le_of_eq q.1)))
  | dropOwner => exact h.elim Or.inl (fun q => Or.inr ⟨q.1, rfl⟩)
  | _ => exact h

theorem oldHandle (h : Retired s f) (tr : Trace s u) (a : Caller) : ¬Owns u a f := by
  have gone : Retired u f := by
    induction tr with
    | here => exact h
    | thenStep _ e ih => exact retiredStep ih e
  intro claim
  rcases gone with older | empty
  · exact (Nat.ne_of_gt older) claim.2.1
  · exact (Option.noConfusion (empty.2.symm.trans claim.2.2))

/-- Loss of a caller alone never frees an in-flight frame. -/
theorem pinnedStep (h : Pinned s t) (e : Event) (other : e ≠ .settle t) :
    Pinned (step s e) t := by
  have ch := project s e t.frame.slot
  unfold Pinned at h ⊢
  generalize (step s e).page t.frame.slot = p' at ch ⊢
  generalize (step s e).issued = n' at ch
  cases ch with
  | fresh _ empty => exact False.elim (Option.noConfusion (empty.2.symm.trans h.2))
  | attach empty => exact False.elim (Option.noConfusion (empty.symm.trans h.2))
  | detach k held exactEvent =>
    have eq : k = t.serial := Option.some.inj (held.symm.trans h.2)
    rw [h.1, eq] at exactEvent
    exact False.elim (other exactEvent)
  | _ => exact h

inductive Waiting (start : State) (t : Ticket) : State → Prop where
  | here : Waiting start t start
  | thenStep {s : State} (prev : Waiting start t s) (e : Event) (other : e ≠ .settle t) :
      Waiting start t (step s e)

theorem pinnedUntilSettlement (h : Pinned s t) (wait : Waiting s t u) :
    Pinned u t ∧ ¬Free (u.page t.frame.slot) := by
  have kept : Pinned u t := by
    induction wait with
    | here => exact h
    | thenStep _ e ne ih => exact pinnedStep ih e ne
  exact ⟨kept, fun empty => Option.noConfusion (empty.2.symm.trans kept.2)⟩

def IssuedPins (s : State) : Prop := ∀ i k, (s.page i).active = some k → k ≤ s.issued

theorem issuedStep (h : IssuedPins s) (e : Event) : IssuedPins (step s e) := by
  intro i k held
  have ch := project s e i
  generalize (step s e).page i = p' at ch held
  generalize (step s e).issued = n' at ch ⊢
  cases ch with
  | keep | dropOwner => exact h i k held
  | elsewhere => exact Nat.le.step (h i k held)
  | fresh | detach => contradiction
  | attach =>
    have eq : s.issued + 1 = k := Option.some.inj held
    exact Nat.le_of_eq eq.symm

def Spent (s : State) (t : Ticket) : Prop :=
  t.serial ≤ s.issued ∧ (s.page t.frame.slot).active ≠ some t.serial

theorem spentStep (h : Spent s t) (e : Event) : Spent (step s e) t := by
  have ch := project s e t.frame.slot
  unfold Spent at h ⊢
  generalize (step s e).page t.frame.slot = p' at ch ⊢
  generalize (step s e).issued = n' at ch ⊢
  cases ch with
  | keep | dropOwner => exact h
  | elsewhere => exact ⟨Nat.le.step h.1, h.2⟩
  | fresh | detach => exact ⟨h.1, by simp⟩
  | attach =>
    refine ⟨Nat.le.step h.1, ?_⟩
    intro stepEq
    have eq : s.issued + 1 = t.serial := Option.some.inj stepEq
    have bound := h.1
    rw [← eq] at bound
    exact (Nat.not_succ_le_self s.issued) bound

private theorem spentCannotSettle (h : Pinned s t) (issued : IssuedPins s)
    (tr : Trace (step s (.settle t)) u) : step u (.settle t) = u := by
  have spent : Spent u t := by
    induction tr with
    | here =>
      simp only [step, if_pos h, Spent, setAt, if_true]
      exact ⟨issued _ _ h.2, by simp⟩
    | thenStep _ e ih => exact spentStep ih e
  exact if_neg (fun pin : Pinned u t => spent.2 pin.2)

/- The conservation equation counts pins as a subset, never a fourth category. -/

def available (p : Page) : Nat := if Free p then 1 else 0
def owned (p : Page) : Nat := if p.owner.isSome then 1 else 0
def retiring (p : Page) : Nat := if p.owner.isNone && p.active.isSome then 1 else 0
def pins (p : Page) : Nat := if p.active.isSome then 1 else 0

theorem partition (p : Page) :
    available p + owned p + retiring p = 1 ∧ pins p ≤ owned p + retiring p := by
  rcases p with ⟨g, who, active⟩
  cases who <;> cases active <;> simp [available, Free, owned, retiring, pins]

inductive Pool where | ordinary | reserve

def count (s : State) (kind : Page → Nat) : Pool → Nat
  | .ordinary => kind (s.page .a) + kind (s.page .b)
  | .reserve => kind (s.page .reserve)

def capacity : Pool → Nat
  | .ordinary => 2
  | .reserve => 1

def Conserved (s : State) : Prop := ∀ pool,
  count s available pool + count s owned pool + count s retiring pool = capacity pool ∧
  count s pins pool ≤ count s owned pool + count s retiring pool

theorem conserved (s : State) : Conserved s := by
  have a := partition (s.page .a)
  have b := partition (s.page .b)
  have r := partition (s.page .reserve)
  intro pool
  cases pool <;> simp only [count, capacity] <;> omega

def Invariant (s : State) : Prop := OwnersLive s ∧ IssuedPins s ∧ Conserved s

theorem initialized : Invariant initial := by
  refine ⟨?_, ?_, conserved _⟩
  · intro i a; simp [initial]
  · intro i k; simp [initial]

theorem preserved (h : Invariant s) (e : Event) : Invariant (step s e) :=
  ⟨ownersStep h.1 e, issuedStep h.2.1 e, conserved _⟩

theorem invariantFrom (h : Invariant s) (tr : Trace s u) : Invariant u := by
  induction tr with
  | here => exact h
  | thenStep _ e ih => exact preserved ih e

theorem invariant (tr : Trace initial u) : Invariant u :=
  invariantFrom initialized tr

theorem noRetiredOwner (reach : Trace initial s) (hc : Current s c)
    (tr : Trace (step s (.revoke c)) u) (i : Slot) : (u.page i).owner ≠ some c := by
  have live := (invariantFrom (preserved (invariant reach) (.revoke c)) tr).1
  exact fun claimed => (generationSafe hc tr).2 (live i c claimed)

theorem duplicateSettlement (reach : Trace initial s) (h : Pinned s t)
    (tr : Trace (step s (.settle t)) u) : step u (.settle t) = u :=
  spentCannotSettle h (invariant reach).2.1 tr

theorem confirmedRetirement (h : Pinned s t) (gone : (s.page t.frame.slot).owner = none) :
    Free ((step s (.settle t)).page t.frame.slot) := by
  simp only [step, if_pos h, Free, setAt, if_true, gone, and_self]

/- A concrete witness of a reachable retirement and immediate reuse.
   Exercise nonempty transitions so a model that rejects everything cannot pass. -/
private def q1 : Caller := ⟨.q, 1⟩
private def q2 : Caller := ⟨.q, 2⟩
private def f1 : Handle := ⟨.a, 1⟩
private def f2 : Handle := ⟨.a, 2⟩
private def t1 : Ticket := ⟨f1, 1⟩
private def t2 : Ticket := ⟨f2, 2⟩
private def pinned : State :=
  [.admit .q, .allocate q1 .a false, .pin q1 f1].foldl step initial
private def retired : State :=
  [.revoke q1, .admit .q, .idle, .allocate q2 .a false].foldl step pinned
private def reused : State :=
  [.settle t1, .allocate q1 .a false, .allocate q2 .a false, .pin q2 f2, .settle t1].foldl step retired

example : Current pinned q1 ∧ Owns pinned q1 f1 ∧ Pinned pinned t1 := by decide
example : Current retired q2 ∧ ¬Current retired q1 ∧ Pinned retired t1 ∧
    (retired.page .a).owner = none ∧ ¬Free (retired.page .a) := by decide
example : Owns reused q2 f2 ∧ Pinned reused t2 ∧ ¬Owns reused q1 f1 := by decide

#print axioms invariant
#print axioms generationSafe
#print axioms noRetiredOwner
#print axioms releaseRetires
#print axioms revokeRetires
#print axioms oldHandle
#print axioms pinnedUntilSettlement
#print axioms duplicateSettlement
#print axioms confirmedRetirement

end K7
