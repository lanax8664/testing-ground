# V.A.T.S. de New Vitas frente a New Vegas retail (PC)

Escrito el 2026-12-02. Fuentes:
- nuestro código (`src/world.rs`, `crates/nvv-game/src/vats.rs`);
- NVForever (`crates/fnv-combat/src/vats.rs`, `docs/design/vats-classic.md`);
- los ajustes del juego leídos de `FalloutNV.esm` (solo lectura);
- fallout.wiki, la página de V.A.T.S. de New Vegas. Solo se pudo leer un resumen, así que lo que viene solo de ella dice "(wiki)" y hay que confirmarlo en el PC.

La implementación usa esas fuentes. El índice público de fnv_decomp identifica la rutina de acierto y las de cámara del ejecutable de Steam 1.4.0.525. Para incorporar el comportamiento en New Vitas se usarán observaciones en el PC y los registros del juego, siguiendo la regla de clean-room de NVForever.

## Lo que ya es como en retail

| Qué | Retail | Nosotros |
|---|---|---|
| Tiempo al elegir objetivos | Parado (wiki) | Parado (`Mode::Aiming`) |
| Daño que recibe el jugador | 75 % (wiki); `fVATSPlayerDamageMult` = 0,75 en el ESM | 0,75, leído del ESM |
| Bonus de crítico | `fVATSCriticalChanceBonus` = 5 en el ESM; +5 % (wiki) | +5, leído del ESM, aplicado a los disparos del jugador |
| Armas automáticas | Siempre disparan la ráfaga entera (wiki) | Ráfaga entera; si una marca no llega a disparar, se devuelven sus AP |
| AP máximos | 65 + 3 × Agilidad | Igual |
| Cambiar de objetivo con AP restantes | Sí (wiki) | Sí |

## Diferencias (lo que hace que "no se sienta como New Vegas")

1. **El porcentaje de acierto no sale de la fórmula del juego.**
   - Es una curva de NVForever ajustada con 9 muestras de retail, y se desvía hasta 8 puntos.
   - No usa directamente los ajustes del juego, como `fVATSDistanceFactor` (= 2,0 en el ESM).
   - Es lo que más se nota al jugar. Arreglo: medir en el PC (ver el plan abajo).
2. **Cuesta entrar en V.A.T.S.**
   - El port acepta actores sin tabla de partes o pose de esqueleto y ofrece el torso como objetivo de cuerpo entero.
   - Sigue usando el cono de 55° y el alcance configurado, con 5000 unidades por defecto. Queda medir ambos límites en PC.
3. **Objetivos especiales.**
   - Según la wiki: los enemigos invisibles salen con 0 % pero se pueden marcar; las minas no se pueden apuntar; los explosivos lanzados salen con 0 % en PC.
   - NVForever tenía planeado añadir minas como objetivo (§9b). Para New Vegas eso sería un error: no hay que hacerlo.
   - Las partes cubiertas pueden marcarse si alguna parte del actor queda visible. Cuando el centro de una parte está cubierto, el port prueba cuatro puntos cercanos y reduce el porcentaje según los puntos visibles. La cobertura total de una parte da 0 %. Un disparo hitscan fallido a esa parte deja un impacto en la cobertura. Falta contrastar estos porcentajes con retail.
4. **Cámara.**
   - New Vitas ya alterna entre hombro, objetivo y primera persona a 0,25 de velocidad. Falta reproducir la selección de tomas por ataque y la kill cam.
   - En retail hay tomas cinemáticas en tercera persona. La wiki no da los detalles, así que hay que mirarlo en el PC.
   - Las tomas de cámara del juego (CAMS) están en el ESM; NVForever las describe en `vats-classic.md`.
5. **Cuerpo a cuerpo y sin armas.**
   - Nuestro jugador corre hasta el objetivo o aparece a su lado, una lógica que viene de Dead Eye.
   - El alcance (`fVATSMeleeReachMult` 2 × alcance, máximo 300) es el de NVForever, que usa los valores por defecto porque el ESM no los cambia.
   - Faltan los ataques especiales (wiki): uno por arma cuerpo a cuerpo con Melee 50; sin armas, Uppercut y Stomp con 50 y Cross con 75, a 20 AP cada uno.
   - La wiki dice que el daño cuerpo a cuerpo se dobla en V.A.T.S. (salvo las armas lanzadas). Hay que confirmarlo antes de tocar nada.
6. **Cuándo se reduce el daño al jugador.** Nosotros aplicamos el 0,75 solo mientras se disparan las marcas. Falta comprobar si en retail también cuenta durante la carrera del cuerpo a cuerpo.
7. **Bugs de retail que no copiamos.** Según la wiki, en PC los rifles de palanca, algunas pistolas y el Hunting Revolver disparan por encima del objetivo. Es mejor no imitarlo.

## Plan para dejarlo como retail (legal, sin código ajeno)

Los dos ajustes de selección y cobertura entran en `newvitas.vpk` y usan las colisiones y datos de actores que ya están en la tarjeta.

1. **Medir en el PC**, con la copia del juego del dueño y la consola:
   - `player.setav guns N` para fijar la habilidad;
   - tres armas: una pistola de 9 mm, un Varmint rifle y una escopeta;
   - un mismo objetivo a varias distancias;
   - anotar el % de cada parte del cuerpo.
   - Unas 30-40 muestras, y además medir cuándo deja de entrar en V.A.T.S. (ángulo y distancia).
2. **Ajustar la fórmula** con esas muestras, usando los ajustes del ESM, y añadir un test con todas ellas.
3. **Implementarlo en New Vitas** o como commit local en NVForever (nunca push).
4. Verificar en Vita la entrada sin esqueleto y los disparos contra cobertura. Después quedan los límites medidos en PC, los ataques especiales y la selección de tomas con kill cam.
