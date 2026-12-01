# Plan de implementación de tests para encontrar errores en BALLS

> Ejecutar por tareas con `superpowers:subagent-driven-development` o `superpowers:executing-plans`. Cada tarea termina con sus pruebas en verde, o fijadas con `#[ignore]` cuando el arreglo queda fuera de alcance, y con una revisión independiente.

**Objetivo**

Ampliar la suite con pruebas que buscan errores, fijar con regresiones los fallos que el reconocimiento ya confirmó y dejar una campaña reproducible para seguir buscando.

**Arquitectura**

Tres capas. Regresiones dirigidas en `tests/cli.rs` y `tests/compiler.rs` para cada fallo confirmado. Propiedades en proceso sobre programas BALLS aleatorios: cada schedule de Guessooor y Dijkstra se reproduce en `verify_swap_witness`, el modelo hacia adelante que ya existe y que no comparte código con la búsqueda hacia atrás. Un diferencial opt-in ejecuta el Huff generado en Huff Neo y compara pila, storage, transient y memoria con un evaluador de referencia.

**Herramientas**

Rust 2021, Cargo, `proptest` 1.x como dev-dependency nueva (API comprobada con 1.12.0), `num-bigint` (ya es dependencia), Huff Neo `hnc` 1.7.1 para las pruebas opt-in y `cargo-llvm-cov` para medir.

**Especificación**

Los criterios están en [Alcance y criterios](#alcance-y-criterios). La evidencia que los motiva está en [Hallazgos del reconocimiento](#hallazgos-del-reconocimiento).

## Hallazgos del reconocimiento

Sondeos del 2026-12-01 sobre `299216b`, con el binario debug salvo donde se indica. Línea base: `cargo test --locked` pasa 52 pruebas y omite 8. Cobertura de líneas 85,05 % (`error_printing.rs` 55,9 %, `exact/sat.rs` 63,1 %, `analysis.rs` 75,1 %).

| # | Entrada | Observado | Destino |
|---|---|---|---|
| H1 | `--output-path` a un archivo con `// balls-insert-end` antes de `// balls-insert-start` | Sale con código 0 y reescribe el archivo duplicando el tramo entre marcadores | Tarea 1, arreglar |
| H2 | `--output-path` a un archivo inexistente, sin marcadores o con finales CRLF | Panic por `unwrap` en `src/main.rs:214`, código 101 | Tarea 1, arreglar |
| H3 | Fuente que termina en `// comentario` sin salto de línea | Error léxico "Unexpected EOF" | Tarea 2, arreglar |
| H4 | Fuente sin tokens: `/* c */`, `// c\n` o solo espacios | Error léxico. El archivo vacío sí compila | Tarea 2, arreglar |
| H5 | `--guess inf` o `--guess 1e30` | Debug: panic "attempt to add with overflow" en `src/scheduling/astar.rs:289`. Release: la suma desborda sin aviso | Tarea 3, arreglar |
| H6 | `fn G(dest) { mstore(0, 1) jump(dest) }` y `fn F(dest, c, v) { mstore(0, v) jumpi(dest, c) }` | Los dos schedulers emiten el salto antes del `mstore`. En `std_evm.rs`, `mstore`, `mstore8`, `mcopy` y los `*copy` no leen `CONTROL_FLOW`; `sstore`, `tstore` y `log*` sí | Task 5, arreglado: todo opcode que escribe estado lee `CONTROL_FLOW` (decisión del 2026-12-01: es un error) |
| H7 | `fn F(a1, …, a12) {}` | No termina en 20 s en release con ningún scheduler. Con 10 entradas tarda 2,6 s y 1,3 s. Una macro aleatoria de 7 sentencias superó 30 s | Tarea 5, fijar. El arreglo es otro plan |
| H8 | 3.000 llamadas anidadas, `iszero(iszero(…))` | Desborda la pila y el proceso aborta por señal | Tarea 5, fijar |
| H9 | `.github/workflows/ci.yml` | Corre clippy, build y fmt. No corre `cargo test` | Tarea 0, arreglar |
| H10 | Bucle final de `get_standard_opcodes_and_deps` | Recorre `op.reads` dos veces y nunca valida `op.writes` | Tarea 4, arreglar |
| H11 | `examples/erc20_balance_of.balls` | No compila: usa `_REQUIRE_NOT` sin declararlo con `extern` | Tarea 4, arreglar |

| H12 | Barrido de la Task 10 con límite de 5 s por caso y 14 procesos en paralelo | Las 32 semillas cortaron en un caso lento. Medidos solos, los programas mínimos (2 o 3 entradas, 4 o 5 sentencias, profundidad 8) tardan entre 0,3 y 4,8 s con Guessooor y entre 0,1 y 1,0 s con Dijkstra en debug. Es H7 en programas chicos | Fijado por H7; límite configurable con `BALLS_FUZZ_SLOW_SECS` |

Resultado del barrido del 2026-12-01, con `BALLS_FUZZ_SLOW_SECS=120`: 32 semillas por 2.000 casos pasan las seis propiedades (replay en el modelo hacia adelante, las dos sopas para la CLI y el diferencial en Huff Neo con los dos schedulers). Ningún error de corrección nuevo. La revisión final corrigió el generador para que los programas largos también devuelvan valores; un segundo barrido (semillas 101 a 132, 1.000 casos) también pasa. Cobertura de líneas: 85,05 % → 90,31 % (`error_printing.rs` 92,4 %, `analysis.rs` 94,2 %, `main.rs` 93,7 %).

Menores, sin tarea en este plan: `x = 0x` reporta "Top-level expression not allowed"; `A<X>()` con `const X` dice "Undeclared local macro arg, constant" aunque ahí no se aceptan constantes; `fn A'()` emite `#define macro A'()`; `fn A(a) -> (o) { o = A(a) }` compila a una macro que se invoca a sí misma; `SemanticError::ReadAndWrite` no se construye en ningún lado; `permit_ma` con `--dijkstra` y profundidad 1024 tarda 18,9 s en debug.

Sondeado sin hallazgos: 120 programas aleatorios por 2 schedulers ejecutados en Huff Neo dieron 231 resultados correctos, 9 compilaciones sin terminar en 10 s (H7) y ningún resultado incorrecto. 17 bundles de prueba manipulados con contenido bien formado pero incorrecto (witness, closure y manifest) fueron rechazados con un error y sin panic.

## Alcance y criterios

- H1 a H5 y H11 tienen cada uno una prueba que falla antes del arreglo y pasa después. El arreglo es el mínimo que pone la prueba en verde.
- H6, H7 y H8 quedan como pruebas `#[ignore]` con el motivo en el atributo. Describen el comportamiento esperado y no se arreglan en este plan.
- Para todo programa generado dentro de las cotas: cada schedule que devuelven Guessooor y Dijkstra se reproduce con `verify_swap_witness` a la misma profundidad; los dos schedulers coinciden en éxito o error; Dijkstra no usa más swaps que Guessooor; la cota inferior del oráculo no supera a Dijkstra; el oráculo no declara `Infeasible` cuando Dijkstra encontró un schedule.
- La CLI termina con código 0 o 1 ante cualquier secuencia de tokens. Con código 1, stdout queda vacío.
- El diferencial contra Huff Neo es opt-in y reproducible por semilla.
- `cargo test --locked` corre en CI.
- Cada fallo nuevo que encuentre la campaña se reduce a un caso fijo y se agrega a la tabla de hallazgos.

## Restricciones generales

- Trabajar en la rama `tests/bug-hunt`, con un commit por tarea y asunto corto en imperativo como pide `AGENTS.md`.
- `cargo test --locked`, `cargo fmt --all --check` y `cargo clippy --workspace --lib --examples --tests --benches --all-features` pasan al cerrar cada tarea. `Cargo.lock` se actualiza en la misma tarea que agrega `proptest`.
- Regresiones de compilador y scheduler en `tests/compiler.rs`, de CLI en `tests/cli.rs`. Las propiedades van en `tests/properties.rs`.
- Las propiedades corren en perfil debug, para que los `debug_assert!` de `src/scheduling/machine.rs` estén activos.
- Cotas del generador: hasta 3 entradas, 4 sentencias, anidamiento 2 y profundidad de pila 8. Con esas cotas el peor caso medido fue 0,47 s en debug. Con 6 sentencias y profundidad 10 aparece H7.
- Semillas fijas en la suite por defecto. `BALLS_FUZZ_SEED` y `BALLS_FUZZ_CASES` cambian la semilla y la cantidad de casos.
- Nombres de pruebas y motivos de `#[ignore]` en inglés, como los existentes.
- Una propiedad que falla es un hallazgo. Se reduce al programa mínimo, se agrega como caso fijo y como fila en la tabla, y su arreglo se decide aparte con `superpowers:systematic-debugging`.

## Casos para revisar

- Fuente con finales de línea CRLF, incluido un comentario en la última línea. Tarea 2.
- Reasignar un nombre, incluida una entrada, y dejar valores sin usar. Tareas 6 y 7.
- Dependencias que vienen de `extern … reads/writes`, de `const` y de `<macro args>`. Tareas 6 y 9.
- Schedules con `Dup(0)`, `Swap(0)` o profundidad mayor a 16. `verify_swap_witness` los rechaza: tarea 7, más el caso fijo de 18 copias.
- Marcadores de `--output-path` repetidos, con contenido después del último. Tarea 1.

## Archivos

| Archivo | Responsabilidad |
|---|---|
| `.github/workflows/ci.yml` | Job `test` |
| `src/main.rs` | `splice_into_huff` y el manejo de su error |
| `src/parser/lexer.rs` | Comentarios al final y fuentes sin tokens |
| `src/scheduling/astar.rs` | Suma saturada del puntaje |
| `src/transformer/std_evm.rs`, `examples/erc20_balance_of.balls` | Validación de `writes` y `extern` faltante |
| `tests/cli.rs`, `tests/compiler.rs` | Regresiones dirigidas y pruebas fijadas |
| `tests/support/mod.rs` | `run_balls` con límite de tiempo y `runner` de proptest |
| `tests/support/program_gen.rs` | Generador de casos y evaluador de referencia |
| `tests/properties.rs` | Propiedades en proceso, sopa de tokens y diferencial contra la EVM |
| `Cargo.toml`, `Cargo.lock` | `proptest` en `[dev-dependencies]` |

## Etapa 1 · Base y fallos confirmados

### Task 0: Rama, línea base y CI

Archivo `.github/workflows/ci.yml`.

- [ ] `git switch -c tests/bug-hunt` y `cargo test --locked`. Esperado: 52 pruebas pasan y 8 se omiten.
- [ ] Agregar un job `test` con la forma del job `build`: checkout, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2` con `key: "test"` y el paso `cargo test --locked`.
- [ ] Commit `Run the test suite in CI`.

### Task 1: `--output-path` sin panics ni corrupción (H1, H2)

Archivos `tests/cli.rs` y `src/main.rs:62-83,211-219`.

- [ ] Agregar `output_path_errors_report_a_diagnostic`. Compila `fn F() {}` con `--output-path` hacia cuatro destinos: una ruta inexistente; un archivo con `"#define macro MAIN() = takes(0) returns(0) {}\n"`; uno con `"head\r\n// balls-insert-start\r\nold\r\n// balls-insert-end\r\ntail\r\n"`; uno con `"head\n// balls-insert-end\nmiddle\n// balls-insert-start\ntail\n"`. En cada caso: `status.code() == Some(1)`, stderr sin `panicked`, stderr con `Failed to read` para la ruta inexistente y con `balls-insert` para los otros, y el archivo destino sin cambios.
- [ ] Agregar `output_path_replaces_only_the_first_marked_region`. Destino `"head\n// balls-insert-start\nold\n// balls-insert-end\ntail\n// balls-insert-start\nkeep\n// balls-insert-end\n"`. Resultado: código 0, el archivo empieza con `"head\n// balls-insert-start\n#define macro F()"`, termina con `"}\n// balls-insert-end\ntail\n// balls-insert-start\nkeep\n// balls-insert-end\n"` y no contiene `old`. Esta prueba ya pasa y protege el comportamiento durante el arreglo.
- [ ] `cargo test --locked --test cli output_path`. Esperado: la primera falla con código 101 en tres destinos y con código 0 en el de marcadores invertidos.
- [ ] En `splice_into_huff`, buscar el marcador final desde `start_index`. En `main`, reemplazar el `unwrap()` por `eprintln!` del error y `std::process::exit(1)`.
- [ ] Repetir el comando. Esperado: las dos pasan. Commit `Report output path errors without panics`.

### Task 2: Comentarios al final y fuentes sin tokens (H3, H4)

Archivos `tests/compiler.rs` y `src/parser/lexer.rs:72-90`.

- [ ] Agregar `comments_and_blank_sources_lex`. `lex(source)` devuelve `Ok` con esta cantidad de tokens: `"fn A() {} // c"` 6; `"fn A() {} // c\r\n"` 6; `"fn A() {} /* c */"` 6; `"/* a */ // b\nfn A() {}"` 6; `"// c"` 0; `"// c\n"` 0; `"/* c */"` 0; `"  \n\t\n"` 0; `""` 0. Además `lex("fn A() {} /* c")` sigue siendo `Err`.
- [ ] `cargo test --locked --test compiler comments_and_blank`. Esperado: falla en `"fn A() {} // c"`.
- [ ] En `lexer()`, terminar el comentario de una línea en `text::newline()` o en `end()`, y aceptar comentarios y espacios aunque no haya ningún token.
- [ ] Repetir el comando y `cargo test --locked`. Commit `Lex trailing comments and sources without tokens`.

### Task 3: Factor `--guess` sin desbordes (H5)

Archivos `tests/compiler.rs` y `src/scheduling/astar.rs:289`.

- [ ] Agregar `guessooor_accepts_any_guess_factor`. Con `graph_for("fn MACRO(a, b, c) -> (x) { x = add(sub(a, b), mul(c, a)) }", "MACRO")` y cada factor de `[f32::INFINITY, 1e30, f32::NAN, -5.0, 0.0]`: `Guessooor::new(factor).try_schedule(&graph, 1024)` es `Ok` y `verify_swap_witness(&graph, 1024, &steps)` es `Ok`.
- [ ] `cargo test --locked --test compiler guessooor_accepts`. Esperado: panic "attempt to add with overflow".
- [ ] Sumar el puntaje con `new_cost.saturating_add(…)`.
- [ ] Repetir el comando. Commit `Saturate the Guessooor score`.

### Task 4: Dependencias de opcodes, ejemplos y diagnósticos (H10, H11)

Archivos `src/transformer/std_evm.rs`, `examples/erc20_balance_of.balls` y `tests/cli.rs`.

- [ ] En `std_evm.rs`, agregar `#[cfg(test)] mod tests` con `every_op_dependency_is_declared`: cada nombre en `reads` y `writes` de cada opcode está en la lista de dependencias. Ya pasa; cubre lo que el bucle no valida. Corregir el segundo bucle para que recorra `op.writes`.
- [ ] Agregar `every_example_compiles` en `tests/cli.rs`: cada `examples/*.balls` compila con el scheduler por defecto, con código 0 y stdout que empieza con `#define macro`. Esperado: falla en `erc20_balance_of.balls` con "Undeclared callable '_REQUIRE_NOT'".
- [ ] Agregar a ese ejemplo la línea `extern _REQUIRE_NOT() stack(1, 0) reads(CONTROL_FLOW)`, igual que en `examples/transfer_ma.balls`. Repetir.
- [ ] Agregar `semantic_errors_report_their_diagnostics`: por cada fila, código 1, stdout vacío y stderr con el fragmento. Ya pasa; sube la cobertura de `error_printing.rs` y `analysis.rs`.

| Fuente | Fragmento en stderr |
|---|---|
| `fn A() {} fn A() {}` | `Duplicate top-level identifier 'A'` |
| `extern M() stack(0, 2)` | `External macro 'M' declares 2 outputs` |
| `fn A(a, a) {}` | `Duplicate function argument identifier 'a'` |
| `fn A<z>() { z = 1 }` | `Cannot assign to an immutable identifier` |
| `const C fn A() { C() }` | `'C' cannot be called` |
| `fn A() { mstore(1) }` | `'mstore' expects 2 stack arguments, got 1` |
| `fn A() -> (x) { x = mstore(0, 1) }` | `The opcode 'mstore' does not return a value` |
| `extern M() stack(0, 0) reads(MEMORY) writes(MEMORY)` | `Duplicate reads-writes identifier 'MEMORY'` |
| `extern M() stack(0, 0) reads(NOPE)` | `Undeclared dependency 'NOPE'` |
| `fn A() { nope() }` | `Undeclared callable 'nope'` |
| `// ñandú 😀\nfn A() -> (b) {}` | `:2:12` |
| `fn A( {}` | `Unclosed delimiter` |

- [ ] `cargo test --locked`. Commit `Validate opcode writes, fix the balance example and cover diagnostics`.

### Task 5: Fijar H6, H7 y H8

Archivos `tests/support/mod.rs` (nuevo), `tests/compiler.rs` y `tests/cli.rs`.

Produce `support::run_balls(source: &str, args: &[&str], timeout: Duration) -> Option<Output>`. Escribe la fuente bajo `env!("CARGO_TARGET_TMPDIR")`, en un archivo cuyo nombre lleva el id de proceso y un contador atómico, ejecuta `env!("CARGO_BIN_EXE_balls")` con stdout y stderr redirigidos a archivos, sondea `try_wait` y devuelve `None` después de matar el proceso si supera el límite. El módulo lleva `#![allow(dead_code)]` porque cada binario de pruebas usa una parte.

- [ ] En `tests/compiler.rs`, `memory_write_stays_before_a_later_jump` con `#[ignore = "pending decision: memory writes are not ordered against jumps"]`. Para las dos fuentes de H6, con la macro llamada `MACRO`: en `huff_for(…)`, la posición de `mstore` es menor que la de `jump`.
- [ ] En `tests/cli.rs`, `unused_inputs_compile_quickly` con `#[ignore = "known bug: unused values make the search factorial"]`. Fuente `fn WIDE(a1, …, a12) {}`. Con `&[]` y con `&["--dijkstra"]`: `run_balls(…, 10 s)` es `Some`, con código 0 y 12 líneas `pop` en stdout.
- [ ] En `tests/cli.rs`, `deeply_nested_expression_reports_a_diagnostic` con `#[ignore = "known bug: deep nesting overflows the stack"]`. Fuente `fn F(a) -> (x) { x = iszero(…iszero(a)…) }` con 3.000 niveles. `run_balls(…, 30 s)` es `Some` y `status.code()` es `Some(0)` o `Some(1)`.
- [ ] `cargo test --locked --test compiler --test cli -- --ignored memory_write unused_inputs deeply_nested`. Esperado: las tres fallan, y esa salida es la evidencia de cada hallazgo. Después `cargo test --locked` pasa.
- [ ] Commit `Pin the jump ordering, unused value and nesting bugs`.

## Etapa 2 · Propiedades en proceso

### Task 6: Generador de casos y evaluador de referencia

Archivos `Cargo.toml`, `Cargo.lock`, `tests/support/mod.rs`, `tests/support/program_gen.rs` (nuevo) y `tests/properties.rs` (nuevo).

Produce:

```rust
// tests/support/mod.rs
pub mod program_gen;
pub fn runner(default_cases: u32) -> proptest::test_runner::TestRunner;
pub fn choices() -> impl Strategy<Value = Vec<u8>>; // prop::collection::vec(any::<u8>(), 0..48)

// tests/support/program_gen.rs
pub const PRELUDE_BALLS: &str;
pub const PRELUDE_HUFF: &str;
pub struct Case {
    pub name: String,
    pub source: String,          // PRELUDE_BALLS seguido de la función `name`
    pub inputs: Vec<BigUint>,    // a1 primero, que es el tope de la pila
    pub outputs: Vec<BigUint>,   // en el orden declarado; la primera queda en el tope
    pub storage: [BigUint; 3],   // claves 0, 1 y 2 al terminar
    pub transient: [BigUint; 3],
    pub memory: [BigUint; 3],    // offsets 0x00, 0x20 y 0x40
    pub msize: BigUint,
}
pub fn build_case(name: &str, choices: &[u8]) -> Case;
```

`runner` toma la cantidad de casos de `BALLS_FUZZ_CASES` o de `default_cases`, y la semilla de `BALLS_FUZZ_SEED` (un `u64`, por defecto 1) repetida en little-endian hasta 32 bytes. Usa `Config { cases, failure_persistence: None, max_shrink_iters: 4096, ..Config::default() }` y `TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &seed))`.

```text
PRELUDE_BALLS
extern XLOAD() stack(1, 1) reads(STORAGE)
extern XSTORE() stack(2, 0) reads(CONTROL_FLOW) writes(STORAGE)
extern XADD(k) stack(1, 1)
const SEVEN
fn LOAD(k) -> (v) { v = sload(k) }
fn STORE(k, v) { sstore(k, v) }
fn BUMP(k) { sstore(k, add(sload(k), 0x1)) }
fn MREAD(p) -> (v) { v = mload(p) }
fn MWRITE(p, v) { mstore(p, v) }
fn ADD3(a, b, c) -> (r) { r = add(a, add(b, c)) }
fn SUBR(a, b) -> (r) { r = sub(b, a) }
fn ADDK<k>(a) -> (r) { r = add(a, k) }

PRELUDE_HUFF
#define constant SEVEN = 0x07
#define macro MAIN() = takes(0) returns(0) { stop }
#define macro XLOAD() = takes(1) returns(1) { sload }
#define macro XSTORE() = takes(2) returns(0) { sstore }
#define macro XADD(k) = takes(1) returns(1) { <k> add }
```

Reglas de `build_case`. Un cursor recorre `choices`: `pick(n)` es el byte siguiente módulo `n`, o 0 cuando se acabaron. La opción 0 es siempre la más simple, así un vector corto o con ceros da un programa chico y la reducción de proptest achica el programa.

- `VALUES`, 11 constantes: 0, 1, 2, 3, 0x1f, 0xff, 0x100, 0x1234567890abcdef, 2^200 + 7, 2^255, 2^256 − 1.
- Entradas: `pick(4)` entradas `a1…`, cada una con valor `VALUES[pick(11)]`.
- Sentencias: `pick(5)`. Tipo por `pick(8)`: 0 `vN = expr`; 1 `sstore(K, expr)`; 2 `mstore(P, expr)`; 3 `tstore(K, expr)`; 4 `STORE(K, expr)` o `XSTORE(K, expr)` según `pick(2)`; 5 `MWRITE(P, expr)`; 6 `BUMP(K)`; 7 según `pick(2)`, reasignar un nombre existente (entrada o variable) con `nombre = expr`, o escribir una llamada a opcode sin asignar. `K` es la clave literal `pick(3)`. `P` es el offset literal 0x00, 0x20 o 0x40.
- `expr` con anidamiento máximo 2; en el fondo siempre es un átomo. Por `pick(4)`: 0 átomo; 1 `OPS[pick(21)]` con sus argumentos; 2 lectura de estado por `pick(6)`: `sload(K)`, `tload(K)`, `mload(P)`, `msize()`, `LOAD(K)` o `XLOAD(K)`, `MREAD(P)`; 3 helper por `pick(4)`: `ADD3(e, e, e)`, `SUBR(e, e)`, `ADDK<0x05>(e)`, `XADD<0x05>(e)`.
- Átomo por `pick(3)`: 0 literal de `VALUES`; 1 nombre existente, o literal si no hay; 2 `SEVEN`.
- Salidas: `pick(4)` nombres existentes, con repetición.
- `OPS`, 21 opcodes: add, mul, sub, diff, div, mod, lt, gt, slt, sgt, eq, iszero, and, or, xor, not, shl, shr, addmod, mulmod, byte.
- Evaluación: `build_case` evalúa mientras genera, en el orden de la fuente y con los argumentos de izquierda a derecha, módulo 2^256. El primer argumento es el tope de la pila: `sub(a, b) = a − b`, `diff(a, b) = a − b`, `lt(a, b) = a < b`, `shl(s, v) = v << s`, `byte(i, x)`. División y módulo por cero dan 0. `slt` y `sgt` comparan en complemento a dos. `SUBR(a, b) = b − a`. `mload`, `mstore` y sus helpers suben `msize` a `offset + 32`.

Pasos:

- [ ] `cargo add --dev proptest`.
- [ ] En `tests/properties.rs`, `generated_cases_are_valid_balls`: para 256 vectores de `choices()`, `build_case("P", &v).source` pasa `lex`, `parse_tokens` sin errores y `validate_and_get_symbols`; la función `P` tiene tantas entradas y salidas como `case.inputs` y `case.outputs`. Además `build_case("P", &[])` no tiene entradas, salidas ni sentencias.
- [ ] `cargo test --test properties generated_cases`. Esperado: no compila, falta `support::program_gen`.
- [ ] Implementar `runner`, `choices` y `build_case`.
- [ ] `cargo test --locked --test properties generated_cases`. Esperado: pasa. Commit `Generate random BALLS programs with a reference evaluator`.

### Task 7: Los schedules se reproducen en el modelo hacia adelante

Archivos `tests/properties.rs` y `tests/compiler.rs`. Consume `build_case`, `runner` y `choices`.

- [ ] En `tests/properties.rs`, `schedules_replay_on_the_forward_model` con 256 casos y `DEPTH = 8`. Para el grafo de `P`, con `guess = Guessooor::new(0.035).try_schedule(&graph, DEPTH)` y `dijkstra = Dijkstra.try_schedule(&graph, DEPTH)`:
  - `guess.is_ok() == dijkstra.is_ok()`.
  - Para cada `Ok`: `verify_swap_witness(&graph, DEPTH, &steps) == Ok(swaps)`, con `swaps` la cantidad de `Step::Swap`, y `format_with_stack_comments(…, 32, 4)` contiene `"#define macro P("`.
  - `swaps(dijkstra) <= swaps(guess)`.
  - Con `search = prove_min_swaps(&graph, DEPTH, 5_000, None).unwrap()` y Dijkstra en `Ok`: `search.lower_bound <= swaps(dijkstra)`, `search.status != ProofStatus::Infeasible` y, si el estado es `Optimal`, `search.upper_bound.unwrap() <= swaps(dijkstra)`.
  - El mensaje de cada falla incluye `case.source`.
  - Cada caso mide su tiempo. Si supera 5 s, la propiedad falla con la fuente: es una instancia de H7 y va a la tabla.
  - Al terminar: al menos la mitad de los casos produjo schedule y al menos uno tuvo algún swap. La prueba imprime los dos conteos.
- [ ] En `tests/compiler.rs`, `fixed_programs_replay_on_the_forward_model` a profundidad 1024. Con Guessooor: todas las funciones de `examples/*.balls`. Con Guessooor y Dijkstra: `fn F(a) -> (a, …, a) {}` con 18 copias; `fn F(_, _, c) -> (_) {}`; `fn F() -> (x) { x = 1 x = 2 }`; `fn F<z>() -> (x, y, w) { x = z y = x w = z }`; `fn F(a, b) -> (x) { x = lt(b, a) }`; `fn F(a, b, n) -> (x) { x = addmod(b, a, n) }`; `fn F() -> (a, b) { a = sload(0) sstore(0, 1) b = sload(0) }`. En todos, `verify_swap_witness` devuelve `Ok` con la cantidad de swaps del schedule.
- [ ] `cargo test --locked --test properties schedules_replay` y `cargo test --locked --test compiler fixed_programs`. Esperado: pasan.
- [ ] Commit `Replay random and fixed schedules on the forward model`.

### Task 8: La CLI no entra en pánico con sopa de tokens

Archivo `tests/properties.rs`. Consume `run_balls` y `runner`.

- [ ] `cli_never_panics_on_token_soup` con 128 casos. La fuente son entre 0 y 40 fragmentos unidos por un espacio, tomados con `prop::sample::select` de: `fn`, `extern`, `const`, `dependency`, `stack`, `reads`, `writes`, `->`, `(`, `)`, `{`, `}`, `<`, `>`, `[`, `]`, `,`, `=`, `A`, `B`, `x`, `y`, `_`, `x'`, `add`, `sub`, `sstore`, `sload`, `mstore`, `caller`, `__ERROR`, `MEMORY`, `0`, `1`, `0x`, `0x1f`, `99999999999999999999`, `// c\n`, `/* c */`, `\n`, `é`. Con `run_balls(&source, &["--max-stack-depth", "6"], 20 s)`: el resultado es `Some`, `status.code()` es `Some(0)` o `Some(1)`, stderr no contiene `panicked`, y con código 1 stdout está vacío.
- [ ] `cargo test --locked --test properties cli_never_panics`. Esperado: pasa.
- [ ] Commit `Check the CLI never panics on token soup`.

## Etapa 3 · Diferencial contra la EVM

### Task 9: El Huff generado coincide con la referencia en Huff Neo

Archivo `tests/properties.rs`. Consume `Case`, `build_case`, `PRELUDE_HUFF` y `runner`.

Produce `fn evm_results(cases: &[Case], dijkstra: bool) -> Vec<(String, bool)>`, que devuelve el nombre de cada prueba y si pasó. Planifica cada caso a profundidad 8 y omite los que no tienen schedule. Arma archivos de hasta 25 casos en `CARGO_TARGET_TMPDIR`, con el id de proceso y la semilla en el nombre: `PRELUDE_HUFF`, las macros del preludio BALLS formateadas una vez, la macro de cada caso y su prueba. Ejecuta `hnc <archivo> test --no-proxy --format json` y lee el reporte partiéndolo por `"name": "`, sin dependencias nuevas.

Plantilla de la prueba de cada caso. Las entradas se empujan de la última a la primera y cada verificación revierte si no coincide:

```text
#define test TEST_<name>() = takes(0) returns(0) {
    0xdeadbeef
    <entradas, de la última a la primera>
    <name>()
    <por cada salida j, en orden>      0x<esperado> eq o<j> jumpi 0x00 0x00 revert o<j>:
    0xdeadbeef eq sent jumpi 0x00 0x00 revert sent:
    msize 0x<msize> eq ms jumpi 0x00 0x00 revert ms:
    <por cada clave k>                 0x0<k> sload 0x<v> eq s<k> jumpi 0x00 0x00 revert s<k>:
    <por cada clave k>                 0x0<k> tload 0x<v> eq t<k> jumpi 0x00 0x00 revert t<k>:
    <por cada offset p>                0x<p> mload 0x<v> eq m<p> jumpi 0x00 0x00 revert m<p>:
    stop
}
```

- [ ] `evm_harness_detects_a_wrong_expectation` con `#[ignore = "requires Huff Neo (hnc)"]`. Un `Case` armado a mano con `fn P0(a1) -> (v1) { v1 = add(a1, 0x01) }`, entrada 2 y el resto en cero: con salida esperada 3 la prueba pasa, con 4 falla.
- [ ] `evm_matches_reference` con el mismo `#[ignore]`. Genera `BALLS_FUZZ_CASES` casos, 200 por defecto, llamados `P0…`. Para `dijkstra` en `[false, true]`: todas las pruebas de `evm_results` pasan y se ejecutó al menos la mitad de los casos. La falla lista cada prueba que no pasó con su `case.source`.
- [ ] `cargo test --locked --test properties evm_ -- --ignored`. Esperado: las dos pasan. El spike previo dio 231 de 231.
- [ ] Commit `Compare generated Huff with a reference evaluator in Huff Neo`.

## Etapa 4 · Campaña y cierre

### Task 10: Barrido largo, triage y cobertura

- [x] Barrido con 32 semillas, en esta máquina o en una con más núcleos que tenga la toolchain de Rust y `hnc` 1.7.1 en `PATH`. Se ejecuta el binario de pruebas directamente, desde la raíz del repositorio, para que las 32 corridas no esperen el bloqueo de Cargo. `BALLS_FUZZ_SLOW_SECS` activa un límite por caso, apagado por defecto porque depende de la carga; en el barrido conviene un valor alto, como 120:

```sh
export bin=$(cargo test --locked --test properties --no-run 2>&1 | sed -n 's/.*(\(.*properties-[^)]*\)).*/\1/p')
seq 1 32 | xargs -P "$(getconf _NPROCESSORS_ONLN)" -n 1 sh -c \
  'BALLS_FUZZ_SEED=$0 BALLS_FUZZ_CASES=2000 BALLS_FUZZ_SLOW_SECS=120 "$bin" --include-ignored > "sweep-$0.log" 2>&1 || echo "seed $0 failed"'
```

- [ ] Por cada semilla que falla: repetirla sola, tomar el programa mínimo del mensaje, clasificarlo (scheduler, dependencias del IR, formateador o harness) y agregarlo como caso fijo en `fixed_programs_replay_on_the_forward_model`, o en `tests/fixtures/compiler_semantics.balls` y `.huff` si necesita la EVM. Agregar la fila a la tabla de hallazgos. Si el arreglo no es de una línea, dejar la prueba con `#[ignore = "known bug: …"]`.
- [ ] `cargo llvm-cov --locked --summary-only` y anotar el total junto a la línea base de 85,05 %.
- [ ] `cargo fmt --all --check`, clippy y `cargo test --locked`. Commit `Record the sweep findings`. El pull request resume el cambio de comportamiento, lista las verificaciones corridas e incluye la entrada BALLS mínima de cada hallazgo, como pide `AGENTS.md`.
