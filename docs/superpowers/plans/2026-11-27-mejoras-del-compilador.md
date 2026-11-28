# Plan de implementación de mejoras del compilador BALLS

> Para ejecutar el plan por tareas, usar `superpowers:subagent-driven-development` o `superpowers:executing-plans`. Cada tarea tiene su propio ciclo de prueba y revisión.

**Objetivo**

Corregir los casos en que BALLS emite Huff con un comportamiento distinto del programa fuente y mejorar el manejo de límites de pila, memoria y errores de la CLI.

**Arquitectura**

El análisis semántico calcula los efectos de las funciones y rechaza llamadas que el IR no puede representar. El scheduler conserva su interfaz pública y ofrece una variante falible a la CLI. Las pruebas de Rust cubren cada corrección y Huff Neo ejecuta los casos de semántica sobre el código generado.

**Herramientas**

Rust 2021, Cargo, Chumsky, Ariadne, Clap y Huff Neo (`hnc`). [Pruebas nativas de Huff Neo](https://www.huff-neo.rs/huff-language/tests.html)

**Especificación**

Los criterios de aceptación están en [Alcance y criterios](#alcance-y-criterios), en este mismo documento.

## Alcance y criterios

- Las llamadas internas preservan el orden con otras operaciones que comparten dependencias. Las anotaciones explícitas se conservan y se suman a los efectos inferidos. Las declaraciones `extern` siguen aportando su propio resumen.
- Las macros de múltiples salidas se pueden definir y emitir. Las llamadas desde BALLS a una macro interna con más de una salida se rechazan durante el análisis semántico.
- `diff(a, b)` emite la resta ordenada `a - b` módulo `2²⁵⁶`.
- El límite de pila se comprueba en entradas, salidas y estados visitados al planificar cada macro. El cálculo de los picos al expandir macros queda fuera de este plan. Un candidato que requiere un `SWAP` imposible se descarta y la búsqueda puede seguir.
- El scheduler libera sus colecciones al terminar y limita el tamaño de la reserva inicial. Conserva el costo y el orden de los pasos para el mismo grafo cuando el único cambio es la reserva.
- La salida estándar exitosa de la CLI se puede compilar directamente con `hnc`. Los mensajes de estado y los diagnósticos van a stderr. Una fuente inválida o un formato inválido produce un error legible y un código de salida distinto de cero.
- Los nombres que empiezan con una palabra reservada se aceptan como identificadores completos. Las palabras reservadas exactas conservan su significado.

## Restricciones generales

- Trabajar sobre `src/` y agregar únicamente las pruebas que fijan estos casos. El ejemplo de mint, los archivos Huff generados y la gramática de dependencias quedan fuera del diff.
- Usar las dependencias de Cargo existentes. Las pruebas de Rust se ejecutan sin herramientas externas. La prueba EVM se ejecuta aparte con `hnc` y sin RPC.
- Mantener las firmas existentes de `gen_ir` y `AStarScheduler::schedule`. Conservar las formas válidas de la DSL salvo las llamadas de múltiples salidas descritas arriba.
- Antes de cerrar cada tarea, correr su prueba en rojo, verificar la causa del fallo y repetir en verde. Registrar un commit por tarea al ejecutar el plan, con solo los archivos de esa tarea.

## Casos para revisar

- Escritura indirecta en memoria y lectura en una expresión anidada, con referencias a funciones definidas más adelante. Tarea 1.
- Llamadas sin retorno, con un retorno y con múltiples retornos. Tarea 2.
- Resta con el orden inverso al que ya tiene la pila. Tarea 3.
- Macro vacía con límite cero, macro pasante justo en el límite y candidato local inviable. Tarea 4.
- EOF tras un comentario Unicode, configuración de formato inválida, nombres con prefijo reservado y salida en modo `--verbose`. Tareas 6 a 8.

## Archivos

| Archivo | Responsabilidad en el plan |
|---|---|
| `src/transformer/analysis.rs` | Resumir efectos y validar la aridad de las llamadas |
| `src/transformer/std_evm.rs` | Desactivar la permutación de `diff` |
| `src/scheduling/astar.rs`, `src/main.rs` | Exponer y usar la planificación falible, y limitar reservas |
| `src/main.rs`, `src/scheduling/astar.rs`, `src/parser/error_printing.rs` | Enviar mensajes a stderr |
| `src/parser/types.rs`, `src/parser/lexer.rs`, `src/huff_formatter.rs` | Resolver EOF, reconocer identificadores y validar parámetros de formato |
| `tests/compiler.rs`, `tests/cli.rs` | Regresiones de análisis, IR, Huff generado y CLI |
| `tests/fixtures/compiler_semantics.balls`, `tests/fixtures/compiler_semantics.huff` | Fuentes y aserciones de los casos que ejecuta `hnc` |

## Etapa 1 · Semántica del código generado

### Tarea 1 · Propagar los efectos de las funciones internas

Archivos `src/transformer/analysis.rs` y `tests/compiler.rs`. El IR sigue consumiendo `Function.reads` y `Function.writes`.

- [ ] Agregar `internal_call_preserves_memory_order`. En `tests/compiler.rs`, usar una ayuda `fn symbols_for(source: &str) -> Result<Symbols, Vec<SemanticError>>` que llama a `lex`, `parse_tokens` y `validate_and_get_symbols` sobre fuentes sintácticamente válidas. Definir `READ_WORD` antes de `MIDDLE` e `INNER`. `READ_WORD` ejecuta `mstore(0x00, 0x2a)` y devuelve el resultado de `MIDDLE()`. `MIDDLE` devuelve el resultado de `INNER()` e `INNER` devuelve `add(mload(0x00), 0x01)`. Buscar los nodos por `ValueSource` y comprobar que `graph.nodes[middle_id].post.contains(&mstore_id)`.
- [ ] Agregar `internal_effects_merge_annotations_and_externs`. Usar una función con `reads(MEMORY)` que llama a `extern TOUCH() stack(0, 0) writes(MEMORY)` y `extern INSPECT() stack(0, 0) reads(BALANCES)`. Su resumen debe incluir `MEMORY` en escrituras y `BALANCES` en lecturas, y una llamada a esa función no debe depender de su propio nodo.
- [ ] Ejecutar `cargo test --locked --test compiler internal_` y comprobar que faltan las dependencias esperadas.
- [ ] Agregar `fn infer_internal_effects(symbols: &mut Symbols)` y llamarla después de que el análisis existente termine sin errores. Recorrer las llamadas de cada cuerpo, incluidos los argumentos de pila anidados. Partir de las anotaciones explícitas y los efectos de opcodes y `extern`. Propagar las dependencias de funciones internas hasta que los conjuntos se estabilicen. Deduplicar por nombre de dependencia y eliminar del resumen de lecturas las dependencias que también aparecen como escrituras. Guardar los resúmenes en los `Function` de `Symbols` en orden determinista. El cálculo converge incluso si el grafo contiene un ciclo.
- [ ] Repetir `cargo test --locked --test compiler internal_` y verificar las dos pruebas. Preparar un commit de propagación de efectos.

### Tarea 2 · Validar las salidas de las llamadas

Archivos `src/transformer/analysis.rs` y `tests/compiler.rs`. Depende solo de las ayudas de prueba creadas en la tarea 1.

- [ ] Agregar `rejects_calls_with_multiple_outputs`. Con `fn PAIR(a, b) -> (a, b) {}`, comprobar que `PAIR(1, 2)` se rechaza como sentencia y como valor, con cantidad `2` y span de la llamada. Agregar `accepts_supported_macro_arities`. La definición `PAIR` sola sigue emitiendo `returns(2)`, una llamada de cero salidas funciona como sentencia y una llamada de una salida funciona en una asignación. Usar una llamada de cero salidas como valor sigue produciendo `NoOutputFromCall`.
- [ ] Ejecutar `cargo test --locked --test compiler macro_arities` y `cargo test --locked --test compiler rejects_calls_with_multiple_outputs`. Para el rojo, comprobar solo `is_err()` hasta que exista la variante tipada. La primera prueba debe pasar y la segunda debe fallar para el caso de sentencia.
- [ ] Agregar `SemanticError::UnsupportedCallOutputCount { ident: String, count: usize, span: Span }`. En la rama `Symbol::Function` de `validate_expression`, devolver este error para `outputs.len() > 1` y conservar `NoOutputFromCall` cuando se pide un valor de una función de cero salidas.
- [ ] Repetir los dos comandos y verificar que ambos pasan. Preparar un commit de validación de aridad.

### Tarea 3 · Mantener el orden de los operandos de `diff`

Archivos `src/transformer/std_evm.rs` y `tests/compiler.rs`.

- [ ] Agregar `diff_preserves_operand_order`. Compilar `fn DELTA(a, b) -> (out) { out = diff(b, a) }`. Con Dijkstra, la secuencia de instrucciones debe contener `swap1` antes de `sub`. `sub(b, a)` con la misma entrada debe tener el mismo efecto.
- [ ] Ejecutar `cargo test --locked --test compiler diff_preserves_operand_order` y comprobar que hoy falta el `swap1`.
- [ ] Registrar `diff` con `Op::pure("diff", 2, true)` y conservar su emisión como `sub`.
- [ ] Repetir la prueba y verificar que pasa. Preparar un commit de orden de operandos.

## Etapa 2 · Búsqueda de secuencias de pila

### Tarea 4 · Validar el límite y descartar candidatos inviables

Archivos `src/scheduling/astar.rs`, `src/main.rs` y `tests/compiler.rs`.

- [ ] Agregar `schedule_enforces_endpoint_depth`. Una macro pasante de dos elementos debe fallar a profundidad 1 y compilar a profundidad 2. Una macro vacía debe compilar a profundidad 0. Cubrir una macro con una entrada y dos salidas y otra con dos entradas y una salida.
- [ ] Agregar `schedule_skips_unreachable_swap`. Definir `extern DISCARD() stack(17, 0)` y `fn WIDE(a0, …, a17) -> ()` que pasa `a0, …, a16` a `DISCARD` en ese orden. Usar el factor `0.035` de la CLI. `Guessooor` debe emitir `DISCARD()` seguido de `pop`. Agregar `schedule_reports_unreachable_start` para una macro pasante de 18 entradas que invierte solo `a0` y `a17` en la lista de salidas. Debe devolver un error si el intercambio directo excede la profundidad 16.
- [ ] Ejecutar `cargo test --locked --test compiler schedule_` y confirmar los fallos existentes de límite y candidato. En rojo se pueden usar llamadas a `schedule` y capturar el pánico para comprobar la diferencia. Cambiar las aserciones al resultado tipado al agregar `try_schedule`.
- [ ] Agregar `AStarScheduler::try_schedule(self, graph: &IRGraph, max_stack_depth: usize) -> Result<(Vec<Step>, SchedulingTracker), ScheduleError>` con implementación por defecto. Usar `ScheduleError::EndpointTooDeep { required: usize, limit: usize }` cuando `max(input_ids.len(), output_ids.len())` excede el límite, antes de reservar memoria. Usar `ScheduleError::NoSchedule { limit: usize }` cuando se agota la búsqueda o un estado inicial completo requiere un intercambio imposible. Mantener `schedule` como envoltorio compatible. La CLI usa `try_schedule` y muestra el nombre de la macro y la causa en stderr. Rechazar `--max-stack-depth 1025` antes de planificar.
- [ ] Descartar el vecino cuando `BackwardsMachine::apply` devuelve el error por `SWAP` inválido. Mantener las aserciones de invariantes del grafo. No cambiar la prioridad de los candidatos válidos.
- [ ] Repetir `cargo test --locked --test compiler schedule_`. Ejecutar `cargo run --locked -- --max-stack-depth 1 examples/just_dup.balls` y comprobar que la CLI sale con código distinto de cero, nombra la macro en stderr y deja stdout vacío. Preparar un commit del manejo de límites.

### Tarea 5 · Acotar la reserva inicial y liberar la memoria de búsqueda

Archivos `src/scheduling/astar.rs` y sus pruebas unitarias.

- [ ] Agregar `scheduler_reservation_is_bounded`. Para un estado con 34 bloqueos y un límite de pila de `1024`, verificar que la estimación por defecto no supera `4096`. Guardar la salida Huff de `examples/transfer_ma.balls` y registrar la estimación actual de `--verbose` antes del cambio.
- [ ] Ejecutar `cargo test --locked scheduler_reservation_is_bounded` y confirmar que falla por una estimación superior al límite.
- [ ] Usar multiplicación saturada en `estimate_explored_map_size` y limitar la reserva efectiva de la cola y el mapa a `4096` entradas iniciales. Quitar ambos `mem::forget` y dejar que Rust libere las colecciones al retornar. La búsqueda puede crecer por encima de esa reserva.
- [ ] Repetir la prueba, comprobar que la salida Huff de `TRANSFER` conserva la misma secuencia de instrucciones y registrar la nueva estimación. Si se mide RSS, usar la misma configuración de compilación optimizada y la misma entrada multifunción antes y después. Preparar un commit de memoria.

## Etapa 3 · CLI y validación con Huff Neo

### Tarea 6 · Separar Huff y mensajes de la CLI

Archivos `src/main.rs`, `src/scheduling/astar.rs`, `src/parser/error_printing.rs` y `tests/cli.rs`.

- [ ] Agregar `stdout_contains_only_huff` en `tests/cli.rs`, usando `env!("CARGO_BIN_EXE_balls")` y `examples/just_dup.balls`. Comparar stdout de una ejecución normal con `--verbose`. Las dos deben tener exactamente el mismo Huff, sin la línea de finalización. El estado y las estadísticas deben aparecer en stderr. Agregar `syntax_diagnostics_go_to_stderr` con un token inesperado antes de EOF y comprobar salida estándar vacía y diagnóstico en stderr.
- [ ] Ejecutar `cargo test --locked --test cli stdout_contains_only_huff` y `cargo test --locked --test cli syntax_diagnostics_go_to_stderr`. Comprobar qué mensajes se mezclan actualmente con stdout.
- [ ] Cambiar los mensajes de progreso, el reporte del scheduler y el render de Ariadne a stderr. Conservar en stdout únicamente el texto Huff cuando se compila sin `--output-path`.
- [ ] Repetir ambos comandos y comprobar que pasan. Preparar un commit de salida de CLI.

### Tarea 7 · Diagnosticar fuentes y parámetros de formato inválidos

Archivos `src/parser/types.rs`, `src/parser/error_printing.rs`, `src/huff_formatter.rs`, `src/main.rs` y `tests/cli.rs`.

- [ ] Agregar `malformed_source_reports_a_diagnostic` para `fn INCOMPLETE() {`, la misma entrada con un comentario final Unicode terminado en salto de línea y una llamada a una función que no existe. Incluir un error léxico con un carácter inesperado. Cada ejecución debe tener stdout vacío, diagnóstico con ubicación en stderr y salida distinta de cero, sin volcado del pánico.
- [ ] Agregar `invalid_format_arguments_report_a_diagnostic` con `--comment 3` y la sangría por defecto. Verificar también `--indent 4 --comment 16`, el mínimo aceptado. Incluir una prueba directa para que `validate_format_params(32, usize::MAX)` devuelva un error sin desbordarse.
- [ ] Ejecutar `cargo test --locked --test cli` y las pruebas de validación de formato. Confirmar los fallos correspondientes a EOF, léxico, semántica y formato.
- [ ] En `resolve_span_span`, manejar spans vacíos, intervalos al final de tokens y listas vacías con rangos de longitud cero. En la CLI, usar `src.chars().count()` como posición de EOF cuando el índice empieza al final de la lista.
- [ ] Reutilizar Ariadne para imprimir errores léxicos con sus spans de origen y errores semánticos con sus spans resueltos. Mostrar el nombre de la función y la cantidad de salidas en `UnsupportedCallOutputCount`. Usar `validate_format_params` antes de planificar y calcular el mínimo con `checked_add`. Conservar la firma del formateador y calcular su ancho con `saturating_sub` para evitar el desbordamiento si el ancho pedido es menor que la sangría.
- [ ] Repetir `cargo test --locked --test cli` y las pruebas de formato añadidas. Preparar un commit de diagnósticos.

### Tarea 8 · Reconocer identificadores completos

Archivos `src/parser/lexer.rs` y `tests/cli.rs`.

- [ ] Agregar `keyword_prefix_is_part_of_identifier` con `fn stack_helper() {}` y `fn KEEP(reads_count) -> (reads_count) {}`. Ambas definiciones deben compilar. `fn stack() {}` debe seguir rechazándose. Agregar un identificador como `reads_count'` para comprobar que el sufijo se conserva.
- [ ] Ejecutar `cargo test --locked --test cli keyword_prefix_is_part_of_identifier` y confirmar que falla por el prefijo reservado.
- [ ] Clasificar las palabras reservadas después de consumir el identificador completo. Conservar el span y el sufijo de apóstrofes. Eliminar el reconocimiento separado de prefijos en `keywords`.
- [ ] Repetir la prueba y comprobar que pasa. Preparar un commit de lexer.

### Tarea 9 · Ejecutar el Huff generado

Archivos `tests/cli.rs` y `tests/fixtures/compiler_semantics.{balls,huff}`. Requiere las tareas 1, 3 y 6.

- [ ] Agregar `huff_neo_executes_generated_code`, una prueba de integración marcada `#[ignore = "requires Huff Neo (hnc)"]`. Compilar la fuente con el scheduler predeterminado y con `--dijkstra`. Para cada salida, anexar el archivo de aserciones, guardarlo en un directorio temporal único y ejecutar `hnc <archivo.huff> test`. Usar stdout tal como lo emitió BALLS.
- [ ] En el archivo de aserciones Huff, definir `MAIN` y dos pruebas con `#define test`. La llamada indirecta de la tarea 1 debe devolver `0x2b`. `DELTA` con `a = 0x03`, `b = 0x0b` debe devolver `0x08`. Ante un valor distinto, ejecutar `revert` dentro de la prueba. Comprobar que `hnc` ejecuta las dos aserciones en cada modo de scheduling.
- [ ] Ejecutar una vez la prueba con el fixture de aserción alterado a un valor incorrecto (`0x2c`) para verificar que `hnc` informa el fallo. Restaurar el valor correcto y ejecutar `cargo test --locked --test cli huff_neo_executes_generated_code -- --ignored`. Debe pasar con ambos schedulers. Preparar un commit de las pruebas Huff Neo.
- [ ] Ejecutar `cargo test --locked`, `cargo fmt --all --check` y `git diff --check`. Revisar que cada criterio de alcance tiene una prueba asociada y que el diff solo contiene los archivos previstos.
