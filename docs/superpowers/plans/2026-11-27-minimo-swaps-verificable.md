# Plan de implementación del mínimo verificable de SWAP en BALLS

> Ejecutar por tareas con `superpowers:subagent-driven-development` o `superpowers:executing-plans`. Cada tarea tiene una prueba, un criterio de aceptación y una revisión independiente.

**Objetivo**

Encontrar una secuencia con el menor número de `SWAP` para una macro BALLS y producir evidencia que permita comprobar ese mínimo por separado.

**Arquitectura**

Un modelo hacia adelante sobre `IRGraph` reproduce secuencias y enumera acciones legales. Un oráculo 0–1 resuelve casos pequeños y genera evidencia de alcanzabilidad. Un backend SAT usa el mismo contrato para macros más grandes y genera un certificado `UNSAT` que verifica una herramienta independiente.

**Herramientas**

Rust 2021, Cargo, Huff Neo, Foundry y, para el backend opcional, CaDiCaL y `drat-trim`. La codificación se basa en el modelo simbólico de pila de SuperStack. [Paper de SuperStack](https://alexeyignatiev.github.io/assets/pdf/abhcirs-pldi24-preprint.pdf) · [CaDiCaL](https://github.com/arminbiere/cadical) · [Verificador DRAT](https://github.com/marijnheule/drat-trim)

**Especificación**

El contrato y los criterios de aceptación están en [Alcance y criterios](#alcance-y-criterios).

## Alcance y criterios

- Optimizar el número de `Step::Swap` emitidos **por macro**, para el IR fijo y una profundidad máxima de pila `D` declarada. Ejecutar cada nodo de cómputo una vez. Respetar el orden de operandos, las variantes semánticamente equivalentes y las dependencias de efectos del IR.
- Considerar `SWAP1` a `SWAP16`, `DUP1` a `DUP16` y `POP` en cualquier posición legal. `SWAP` cuesta `1`. `DUP`, `POP` y `Comp` cuestan `0`. Las operaciones extra de pila pueden formar parte de una solución óptima.
- Tratar cada llamada a macro como una operación atómica con la aridad y los efectos del IR. La profundidad y el conteo certificados se refieren a la macro de BALLS antes de expandir llamadas. Gas, tamaño y equivalencia con reescrituras de los opcodes quedan fuera de esa garantía.
- Emitir `optimal` solo con un testigo reproducido y evidencia que descarte cualquier secuencia con menos swaps en ese modelo. Si falta esa evidencia al agotar un límite, emitir `unproven` junto con el testigo disponible y cotas justificadas. Mantener `infeasible` reservado para imposibilidad demostrada, por ejemplo cuando una de las pilas de interfaz supera `D`.
- Mantener el scheduler habitual y `--dijkstra` disponibles. El modo de prueba es opt-in. Actualizar la explicación del README sobre el alcance de Dijkstra y la diferencia entre el costo emitido y el óptimo certificado.
- Validar las dos regresiones de un swap, contrastar oráculo y SAT en un corpus pequeño y medir la cobertura de certificación sobre las 74 macros del benchmark de HuffSwap. Registrar `unproven` por macro cuando el presupuesto se agote.

## Restricciones generales

- Reusar `IRGraph`, `Step::cost()` y `format_with_stack_comments`. Mantener las firmas públicas del scheduler actual y el contrato de Huff por stdout y diagnósticos por stderr.
- Usar igualdad del estado completo en la búsqueda. Introducir podas de transiciones solo con un argumento de preservación del mínimo para el objetivo `SWAP`.
- Ejecutar las pruebas normales con `cargo test --locked`. Huff Neo, Foundry y SAT tienen pruebas opt-in. Documentar las versiones de las herramientas que se usen para generar y verificar certificados.
- Trabajar sobre copias de los archivos de HuffSwap para regenerar Huff y correr Foundry. Conservar el plan como archivo local fuera de los commits.

## Casos para revisar

- Una operación `DUP` adicional puede reducir la cantidad de swaps. Tareas 1 y 2.
- Dos estados con los mismos valores en distinto orden, o con distinto conjunto de nodos ejecutados, pueden tener continuaciones distintas. Tarea 2.
- Una cota `D` demasiado chica puede excluir el óptimo que existe con mayor profundidad. Tareas 1, 3 y 5.
- Una prueba válida para otro IR, otra profundidad o un horizonte más corto puede dar un falso resultado de optimalidad. Tareas 3, 6 y 7.
- Una llamada opaca puede tener swaps y picos de pila internos. Tareas 1 y 4.

## Archivos

| Archivo | Responsabilidad |
|---|---|
| `src/scheduling/exact.rs`, `src/scheduling/mod.rs` | Estado hacia adelante, replay y búsqueda 0–1 |
| `src/scheduling/exact/certificate.rs` | Evidencia de alcanzabilidad y verificación |
| `src/scheduling/exact/sat.rs` | Horizonte completo, CNF, decodificación y conexión con solver y verificador |
| `src/main.rs`, `README.md` | Modo de prueba, verificación de artefactos, alcance y comandos |
| `tests/exact_swaps.rs`, `tests/cli.rs`, `tests/fixtures/min_swaps.*` | Regresiones simbólicas y casos ejecutables con Huff Neo |
| `tests/huffswap_exact.rs` | Benchmark opt-in contra un checkout de HuffSwap fijado por commit |

## Etapa 1 · Oráculo y prueba reproducible

### Tarea 1 · Modelo hacia adelante y verificador de secuencias

Archivos `src/scheduling/exact.rs`, `src/scheduling/mod.rs` y `tests/exact_swaps.rs`.

- [ ] Agregar `replays_store_then_swap` y `replays_keep_middle`. El primero usa `fn EX(a,b,c,d,e) -> (e,d,c) { mstore(a,b) }` con `D=5` y testigo `Comp(mstore), Swap(2)`. El segundo usa `fn KEEP_MIDDLE(a,b,c) -> (b) {}` con `D=3` y testigo `Pop, Dup(1), Swap(2), Pop, Pop`. Ambos tienen costo `1`. Agregar `rejects_illegal_steps` para operandos no conmutativos invertidos, efecto anterior a un prerrequisito, cómputo repetido u omitido y salida en orden incorrecto. Probar `DUP16` y `SWAP16` legales con pila suficiente y rechazo de `DUP17` y `SWAP17`.
- [ ] Ejecutar `cargo test --locked --test exact_swaps replay` y el caso `rejects_illegal_steps` para establecer el rojo inicial.
- [ ] Implementar `verify_swap_witness(graph: &IRGraph, depth: usize, steps: &[Step]) -> Result<u32, WitnessError>`. El estado usa una pila de IDs ordenada de fondo a cima y un conjunto de nodos ya ejecutados. Inicializar con `graph.input_ids` y esos IDs marcados. La meta requiere todos los nodos ejecutados y la pila invertida igual a `graph.output_ids`, incluyendo repeticiones. Para `Comp`, requerir nodo pendiente, todos sus `post` ya ejecutados y operandos en orden de cima a fondo. Aplicar la permutación de `graph.variants[id]` solo cuando se elige la variante. Consumir la aridad y apilar el ID si `produces_value` es verdadero. Validar la profundidad inicial y cada paso.
- [ ] Exponer internamente una sola transición `apply_step` que utilicen el replay y el enumerador de sucesores. El enumerador prueba todas las profundidades legales de `DUP` y `SWAP`, `POP` y cada `Comp` y variante admisible. Incluir cómputos de resultado descartado y nodos sin salida. Repetir las pruebas con `cargo test --locked --test exact_swaps`.

### Tarea 2 · Búsqueda 0–1 con cotas y presupuesto

Archivos `src/scheduling/exact.rs` y `tests/exact_swaps.rs`. Consume el modelo de la tarea 1.

- [ ] Agregar `oracle_proves_one_swap` para `EX` y `KEEP_MIDDLE`, con mínimo `1`. Agregar `oracle_handles_zero_and_depth_limit` para macro vacía a `D=0`, salidas duplicadas de costo cero y una interfaz que excede `D`. Agregar `small_budget_keeps_valid_incumbent_unproven` con un testigo válido de un swap y presupuesto de cero expansiones. Debe devolver cota inferior `0`, superior `1` y estado `unproven`.
- [ ] Ejecutar `cargo test --locked --test exact_swaps oracle` y el caso de presupuesto antes de implementar.
- [ ] Implementar `prove_min_swaps(graph: &IRGraph, depth: usize, max_states: usize, incumbent: Option<&[Step]>) -> Result<SwapSearch, WitnessError>`. El resultado lleva estado, testigo opcional, cota inferior, cota superior opcional y cantidad de estados. Validar la secuencia inicial si se suministra. Conservar distancias y predecesores por el estado completo. Usar `VecDeque`, insertar acciones de costo cero adelante y de costo uno atrás, y omitir entradas cuyo costo fue superado. Reconstruir y reproducir el testigo. Finalizar con un mínimo cuando se extrae una meta al costo mínimo o cuando se descartan todos los estados por debajo del costo de un testigo válido. Aceptar costo cero de inmediato tras el replay.
- [ ] Limitar estados nuevos antes de insertarlos, contando el inicial. Si se corta una expansión parcial, usar como cota inferior el costo del estado extraído que quedó incompleto, o cero si todavía no se extrajo ninguno. Una búsqueda exhausta sin meta ni testigo devuelve `infeasible`. Repetir `cargo test --locked --test exact_swaps` y comprobar que no se perdieron las soluciones que requieren `DUP` y `POP` de preparación. Incluir una permutación de entradas con costo `1` para comprobar que el reporte cuenta los pasos del testigo.

### Tarea 3 · Evidencia independiente para el oráculo

Archivos `src/scheduling/exact/certificate.rs`, `src/scheduling/exact.rs` y `tests/exact_swaps.rs`.

- [ ] Agregar `checks_optimality_certificate` y casos que quiten un sucesor obligatorio, cambien la profundidad, alteren el testigo o introduzcan una meta en el conjunto de estados de costo bajo. Cada alteración debe rechazarse. Ejecutar `cargo test --locked --test exact_swaps certificate` antes de implementar.
- [ ] Para un testigo de costo `K>0`, conservar un mapa `estado → costo` para el presupuesto `B=K−1`. Verificar que el estado inicial tiene costo `0`, que ninguna meta aparece, que las etiquetas están en `0..=B` y que, para cada transición legal `u → v` de costo `w` con `costo(u)+w <= B`, el mapa incluye `v` con costo a lo sumo `costo(u)+w`. Por inducción, cualquier camino dentro del presupuesto habría llevado a un estado en el mapa. Para `K=0` basta el testigo reproducido y el costo no negativo.
- [ ] Implementar `verify_oracle_certificate(graph: &IRGraph, depth: usize, witness: &[Step], certificate: &OracleCertificate) -> Result<(), CertificateError>`. Vincular la evidencia a la versión del modelo, al IR de entrada y a `D` al serializarla. Validar IDs, dimensiones y profundidad de cada estado leído antes de recorrer sucesores. Mantener la tabla solo para solicitudes de exportación. En la primera versión, la búsqueda y el verificador consideran las mismas transiciones legales sin podas de dominio. Repetir todas las pruebas de `exact_swaps`.

### Tarea 4 · CLI opt-in y ejecución con Huff Neo

Archivos `src/main.rs`, `README.md`, `tests/cli.rs` y `tests/fixtures/min_swaps.{balls,huff}`.

- [ ] Agregar `prove_swaps_reports_outcome_without_polluting_huff`. Verificar que los dos ejemplos producen Huff con `1` swap y un diagnóstico `optimal` con la profundidad y las cotas `1..=1`. Con presupuesto de cero y sin testigo, exigir salida no exitosa y stdout vacío. Agregar una comparación del Huff habitual con la salida anterior a esta tarea.
- [ ] Agregar `--prove-swaps`, `--proof-max-states` con valor inicial de `100000` y `--proof-dir <dir>` para guardar el testigo y su evidencia. En este modo, requerir `--max-stack-depth` explícito y hacer que `--dijkstra` sea incompatible. Un testigo válido con resultado `unproven` puede emitirse con diagnóstico claro. Si falta testigo para alguna macro, devolver error antes de escribir Huff o reemplazar una región de salida. Guardar por macro `manifest.txt`, `witness.steps` y, al certificar, `closure.txt` para la evidencia del oráculo. Usar formato versionado y orden determinista. Agregar `--verify-swap-proof <dir> SOURCE` para reconstruir el IR a partir de la fuente y comprobar los artefactos sin volver a resolver.
- [ ] Agregar la prueba ignorada `huff_neo_executes_min_swap_witnesses`. Concatenar los tests Huff a la salida del modo exacto. En `EX`, comprobar palabra escrita en memoria y orden de salidas. En `KEEP_MIDDLE`, comprobar que retorna `b`. Ejecutar `cargo test --locked --test cli` y `cargo test --locked --test cli huff_neo_executes_min_swap_witnesses -- --ignored`.

## Etapa 2 · Benchmark en HuffSwap

### Tarea 5 · Medir cobertura de certificación y reconstruir HuffSwap

Archivos `tests/huffswap_exact.rs` y `README.md`. Usa la API de la tarea 2 y el replay de la tarea 1.

- [ ] Agregar `huffswap_oracle_benchmark` como prueba ignorada. Leer un checkout provisto en `BALLS_HUFFSWAP_DIR` y fijar para la comparación el commit `ccdd372d0a1f38a41e01c593255951f10a98660a`. Procesar primero `_CALC_AMOUNT_IN` de `src/SWAP/Swap.balls` y luego inventariar los 20 archivos y sus 74 macros. Construir el IR por macro sin requerir que otra macro grande del archivo termine primero. [Fuente fijada de HuffSwap](https://github.com/eugenioclrc/huffswap-v2-core/tree/ccdd372d0a1f38a41e01c593255951f10a98660a)
- [ ] Comparar con Dijkstra y con la variante de dos fases del benchmark previo bajo la misma profundidad cuando estén disponibles. Ejecutar el scheduler de referencia en un proceso separado con límites de tiempo y RAM. Exportar sus `Vec<Step>` en `witness.steps` tras validarlos en el modelo, para usarlos como semillas en SAT. Registrar por macro `archivo`, `macro`, `D`, `backend`, `estado`, `cota_inferior`, `cota_superior`, `swaps_emitidos`, `estados` y `tiempo_ms`. Indicar la RAM pico por proceso. Usar `D=4` para el caso inicial y `D=16` para el barrido, con `100000` estados por macro. Para cada profundidad publicar una fila separada. Una cota de una profundidad menor no certifica el resultado a mayor profundidad.
- [ ] Ejecutar `BALLS_HUFFSWAP_DIR=/ruta/huffswap-v2-core cargo test --locked --test huffswap_exact huffswap_oracle_benchmark -- --ignored --nocapture`. Guardar tabla y logs en un directorio de resultados. El primer hito exige un resultado verificable para `_CALC_AMOUNT_IN` a `D=4`. Una enumeración preliminar con un modelo manual de esa macro encontró un testigo de tres swaps en unos 4.300 estados. Confirmar el costo y la prueba sobre el IR real. La corrida del corpus debe informar estado para las 74 macros.
- [ ] Regenerar Huff en una copia de HuffSwap con sus submódulos fijados. Sustituir regiones generadas, conservar macros escritas a mano y reconstruir los tres `main.huff` según los scripts del proyecto. Para macros sin nuevo testigo, usar el fragmento probado de referencia e identificarlo en el reporte. Ensamblar el par y los mocks con `hnc -e paris`, actualizar `pair.bytecode` y el bytecode embebido en `Factory.sol` en la copia. Adaptar la FFI de los tests para llamar a `hnc` y omitir `--optimize`. Ejecutar `forge test --offline --fuzz-seed 0x1234 --no-match-path 'test/halmos/*'` sobre el bytecode recién generado y comparar los 59 tests ordinarios con el baseline. Registrar aparte el resultado de la suite completa, cuyo baseline tuvo un fallo en Halmos.

## Etapa 3 · SAT con certificado verificable

### Tarea 6 · Horizonte completo y codificación SAT

Archivos `src/scheduling/exact/sat.rs` y `tests/exact_swaps.rs`. Usa el contrato del modelo de la tarea 1.

Para `m` cómputos obligatorios y una consulta de a lo sumo `s` swaps, hay a lo sumo `m+s` acciones `Comp` o `SWAP`. Entre ellas hay como máximo `m+s+1` intervalos de `DUP` y `POP`. Eliminar cada par adyacente `DUPk; POP` deja el estado intacto. Cada intervalo se reduce así a `POP* DUP*` con longitud a lo sumo `2D`. Por lo tanto, **`H = m + s + 2D(m + s + 1)`** cubre todas las secuencias posibles para esa consulta. La longitud del primer testigo solo sirve como referencia de rendimiento.

- [ ] Agregar `complete_horizon_covers_zero_cost_stack_moves` con `m=0, s=0, D=3` y `H=6`, y `m=1, s=0, D=5` y `H=21`. Incluir rechazo por desbordamiento. Agregar una consulta `SAT` de un swap para `KEEP_MIDDLE` con los cinco pasos del testigo legal.
- [ ] Implementar `complete_horizon(ops: usize, swap_cap: u32, depth: usize) -> Result<usize, EncodingError>` con aritmética comprobada. Implementar `encode_swap_bound(graph: &IRGraph, depth: usize, swap_cap: u32) -> Result<SwapCnf, EncodingError>` con generación DIMACS determinista. Acotar tamaño antes de reservar memoria y comunicar `unproven` si el límite se supera.
- [ ] Codificar una acción por paso, profundidad y slots de pila, nodos ejecutados, acciones y precondiciones del modelo, estado inicial y final. Agregar `NOP` solo como sufijo de relleno, ajeno al Huff emitido. Usar una restricción de cardinalidad sobre los pasos que sean `SWAP`. Decodificar el modelo SAT como `Vec<Step>` y revalidarlo mediante `verify_swap_witness`.
- [ ] Ejecutar `cargo test --locked --test exact_swaps horizon` y los casos del codificador. Probar consultas que solo se satisfacen con `DUP` y `POP` de costo cero y casos de operandos invertidos y dependencias de efectos.

### Tarea 7 · Mejorar el testigo y verificar `UNSAT`

Archivos `src/scheduling/exact/sat.rs`, `src/scheduling/exact/certificate.rs`, `src/main.rs`, `README.md` y `tests/exact_swaps.rs`.

- [ ] Agregar `sat_proves_one_swap_and_checks_artifacts` como prueba ignorada para `EX` y `KEEP_MIDDLE`. `SAT(1)` debe producir un testigo de un swap y `UNSAT(0)` un certificado aceptado. Agregar casos con prueba truncada, CNF de otra macro, profundidad o costo alterados y salida `UNKNOWN`. Ninguno de esos casos debe certificar.
- [ ] Agregar `--proof-backend sat` al modo `--prove-swaps`. Tomar un `witness.steps` suministrado por macro con `--proof-seed <dir>` o intentar obtenerlo mediante el oráculo bajo `--proof-max-states`. Validar el testigo y consultar `<= K−1`. Si el solver devuelve `SAT`, reproducir el nuevo testigo y repetir desde su menor costo. Si devuelve `UNSAT`, materializar esa consulta como CNF autónoma y comprobar la prueba con `drat-trim`. Si falta un testigo inicial o se alcanza un límite, devolver `unproven` con las cotas disponibles. El costo cero se certifica por replay.
- [ ] Guardar en el directorio de prueba la versión de codificación, macro, `D`, costo `K`, testigo, DIMACS de la consulta y certificado DRAT. Para verificar, reconstruir la CNF de forma determinista desde el IR, `D` y `K−1`, comparar sus bytes, reproducir el testigo y comprobar el resultado explícito del verificador. Fijar y registrar versiones del solver y verificador.
- [ ] Ejecutar el flujo externo `cadical -t 30 lower.cnf lower.drat` y `drat-trim lower.cnf lower.drat` en los dos casos. Probar el comando `--verify-swap-proof` sobre los artefactos válidos y alterados. Ejecutar `cargo test --locked --test exact_swaps sat_proves_one_swap_and_checks_artifacts -- --ignored`. [CLI de CaDiCaL](https://github.com/arminbiere/cadical/blob/master/src/cadical.cpp) · [Uso de drat-trim](https://github.com/marijnheule/drat-trim#readme)

### Tarea 8 · Comparación cruzada y selección de backend

Archivos `tests/exact_swaps.rs`, `tests/huffswap_exact.rs` y `README.md`.

- [ ] Agregar `sat_matches_oracle_on_small_graphs` como prueba ignorada. Usar un corpus determinista de grafos con hasta tres cómputos y `D <= 4`. Incluir efectos, resultados repetidos y una variante permutable. Para cada costo óptimo `K` certificado por el oráculo, exigir testigo válido para `SAT(K)` y certificado comprobado para `UNSAT(K−1)` si `K>0`.
- [ ] Repetir el benchmark de HuffSwap con SAT sobre `_CALC_AMOUNT_IN`, luego `KCHECK` y las macros pendientes del oráculo. Empezar con 30 segundos por consulta y el mismo `D` publicado por el oráculo. Comparar cobertura de certificación, costo, tiempo, RAM y tamaño de evidencia. Mantener visibles las macros que siguen como `unproven`.
- [ ] Reensamblar con `hnc` y correr la misma suite ordinaria de Foundry para la mejor salida reproducible. Elegir el backend exacto por cobertura y costo de verificación en este corpus. Conservar ambos comandos en el README, con un ejemplo de certificado comprobado y otro de búsqueda interrumpida.
- [ ] Cerrar con `cargo test --locked`, `cargo fmt --all --check`, `git diff --check` y los comandos opt-in de Huff Neo, SAT y HuffSwap. El hito inicial queda completo cuando `EX` y `KEEP_MIDDLE` tienen un testigo de un swap y una prueba verificada de que cero es imposible. La etapa de escalado queda completa con resultados comparables y evidencia reproducible para las macros que se logren certificar.
