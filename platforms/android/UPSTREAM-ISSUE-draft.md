# Draft GitHub issue for mozilla/uniffi-rs

> Status: DRAFT prepared by the Hermitix Twin Android shell effort (2026-12-17).
> Not yet filed. Paste-ready below.

---

**Title:** Kotlin backend: non-flat `[Error]` variant with a field named `message` generates non-compiling Kotlin (triple declaration conflict)

**Affected versions:** uniffi_bindgen 0.29.5 through 0.33.0.
The non-flat branch of `src/bindings/kotlin/templates/ErrorTemplate.kt` is byte-identical
across 0.29.5 / 0.30.0 / 0.33.0 (verified by downloading the crates and diffing).
Compilation verified failing on Kotlin 1.9.25 (K1), 2.1.20, 2.4.21 and 2.5.0 (K2),
including with `languageVersion = 1.9` — the failure is a semantic redeclaration, not a
diagnostic that can be suppressed or version-gated.

**Minimal UDL repro:**

```udl
[Error]
interface MyError {
    InvalidArgument(u16 code, string message);
};
```

**Generated Kotlin (abridged to the offending variant):**

```kotlin
sealed class MyError : kotlin.Exception() {
    class InvalidArgument(
        val code: kotlin.UShort,
        val message: kotlin.String
    ) : MyError() {
        override val message
            get() = "code=${ code }, message=${ message }"
    }
    // ... companion object ErrorHandler ...
}
```

**Compiler output (per variant, three errors):**

```
e: 'message' hides member of supertype 'MyError' and needs 'override' modifier
e: Conflicting declarations: public open val message: String, public final val message: String
e: Overload resolution ambiguity  (at the `${ message }` reference in the composite getter)
```

**Root cause:** the non-flat template emits `val` for *every* variant field — including a
field literally named `message` — while also emitting a body-level `override val message`
providing the composite `Throwable.message` string. When a field is named `message`:

1. the constructor property `val message` hides the inherited open `message`
   (`Throwable.message`, `String?`) without `override` → error;
2. the constructor property and the body `override val message` are two declarations of
   the same name in one class → conflicting declarations;
3. the getter's `${ message }` reference then has two candidates → overload resolution ambiguity.

Fields with any other name (e.g. `reason`, `detail`) compile fine — the collision is
specific to the name `message`, which is also the conventional field name in error
interfaces (our UDL: 13 variants, all `(u16 code, string message)`).

**Suggested fixes (pick one):**

- emit `override val` on the constructor parameter when the field is named `message` and
  drop the body-level composite override (or rename the composite to avoid the collision);
- or exclude a field named `message` from the `val` generation and route it through the
  constructor-supplied `Exception(message)` base (the flat branch already does
  `sealed class X(message: String) : kotlin.Exception(message)`);
- or add a codegen test that compiles every generated error template (this shape appears
  untested — the flat branch and non-`message` non-flat fields do compile).

**Local workaround (what we ship meanwhile):** a build-time mechanical patch on the
generated file (original bindings untouched): constructor parameter becomes
`override val `message`` (String covariantly overrides String?) and the body override
block is removed; `e.message` then yields the raw message instead of the composite
`code=X, message=Y` string. Wire format (lift/lower) is unaffected — this is a
Kotlin-side property declaration only. Documented and reversible in our tree under
`platforms/android/` (see README.md, "Generated-binding patch").
