<div align="center">

# ArchCommander

[English](README.md) · [Français](README.fr.md) · **Español**

**El gestor de archivos de dos paneles para Linux:**
**los gestos de Total Commander, las teclas de yazi y mucho más.**

![Dos paneles lado a lado: un proyecto a la izquierda, fotos a la derecha](docs/images/panneaux.webp)

</div>

Escrito en Rust, se maneja por completo con el teclado o con el ratón, con los colores del tema de [Omarchy](https://omarchy.org).
En inglés, francés y español; [otros idiomas](lang/README.md) se añaden fácilmente.

## Lo que sabe hacer

### Ver qué ocupa espacio

El tamaño de cada carpeta se muestra siempre, sin esperar. `q` lo muestra en anillos: se pasa el ratón, se hace clic y ya se está en la carpeta.

![El contenido de una carpeta en anillos de colores, con la lista de los más pesados](docs/images/anneaux.webp)

### Renombrar cien archivos de una vez

Ctrl+M: fecha de la foto, contador, cámara, título de una canción, parte del nombre… Cada opción muestra lo que da en un archivo real.

![La ventana de renombrado múltiple](docs/images/renommer.webp)

O directamente en la lista: F2, y se abre un cursor en cada nombre. `/001` pone un contador.

![Diez nombres modificados a la vez, numerados del 001 al 010](docs/images/compteur.webp)

### Verlo todo sin abrir nada

Imágenes, PDF, vídeos con su tira de fotogramas, música, archivos comprimidos, tipos de letra, bases de datos, hojas de Excel, documentos de Word: `q` abre la vista previa en el otro panel.

![La ficha de un vídeo: imagen, fotogramas, pistas](docs/images/video.webp)

### Comparar dos archivos o dos carpetas

`=` los pone lado a lado en la ventana, donde se puede tomar un bloque y editar. `Alt+=` compara con la versión de git.

![Dos archivos comparados, con las diferencias enlazadas](docs/images/comparer.webp)

### Y además

| | |
|---|---|
| **Deshacer** | Ctrl+Z deshace copias, traslados, cambios de nombre y envíos a la papelera |
| **SSH** | los servidores de `~/.ssh/config` se abren como una carpeta: copiar, editar, crear |
| **Red** | discos del router, NAS y recursos de Windows encontrados solos, con una tecla |
| **Terminales** | en pestañas, y sobreviven al cierre de la ventana |
| **Claude Code** | el icono de la pestaña dice si trabaja, ha terminado o espera una respuesta |
| **Archivos comprimidos** | zip, 7z, tar… se abren como una carpeta, y sus archivos se pueden modificar |
| **Permisos** | la contraseña de administrador se pide cuando hace falta, y la acción continúa |
| **Búsqueda** | por nombre y dentro de los archivos; filtro aproximado que perdona una errata |
| **Fotos** | rotación sin pérdida de JPG y PNG |
| **Copia** | número de hilos adaptado al disco, espacio comprobado antes, un solo hilo hacia una memoria USB |
| **Notificaciones** | una copia larga terminada, fallida o que espera una respuesta avisa |
| **Memoria** | qué ocupa la RAM, y con qué liberarla |
| **Paleta** | F1 encuentra cualquier comando, favorito o pestaña en unas letras |
| **Barras de herramientas** | fija comandos desde la paleta (Ctrl+D): iconos en color arriba, entre los paneles o a su pie |

## Instalar

### Binario listo para usar

Descarga el archivo para tu máquina (`x86_64` o `aarch64`) desde la [página de versiones](https://github.com/fabiochelly/archcommander/releases/latest) y luego:

    tar xf archcommander-*-linux-*.tar.gz
    cd archcommander-*-linux-*/
    ./archcommander         # probarlo, sin instalar nada
    ./install.sh            # copia en ~/.local/bin, lanzador e icono; --remove para quitarlos

Requiere glibc 2.35 o posterior (Ubuntu 22.04, Debian 12, Fedora 36, Arch…) y una sesión Wayland o X11 con OpenGL.
ArchCommander abre una ventana: necesita una pantalla gráfica y no funciona en una consola de solo texto. No hace falta tarjeta gráfica: sin ella, Mesa dibuja con el procesador.

Si dice que OpenGL no se ha podido iniciar, faltan las bibliotecas, algo habitual en un servidor sin escritorio:

    sudo apt install libegl1 libgl1 libgl1-mesa-dri                  # Debian, Ubuntu
    sudo dnf install mesa-libEGL mesa-libGL mesa-dri-drivers         # Fedora
    sudo pacman -S mesa                                              # Arch

### Desde las fuentes

Se necesita Rust.

    git clone https://github.com/fabiochelly/archcommander
    cd archcommander
    cargo build --release --locked
    ./install.sh            # lanzador e icono; --remove para quitarlos

Sin instalar: `./target/release/archcommander [IZQUIERDA] [DERECHA]`

`./package.sh` crea el archivo para descargar.

## Índice

[Teclas](#teclas) · [Terminales](#terminales) · [Archivos comprimidos](#archivos-comprimidos) · [Memoria](#memoria-del-sistema) · [Red y SSH](#red) ·
[Tamaños](#tamaños-de-las-carpetas) · [Ajustes](#ajustes) · [Idioma](#idioma) · [Equipo](#equipo) · [Carpetas especiales y permisos](#carpetas-especiales-y-permisos) ·
[Pestañas](#pestañas) · [Renombrado múltiple](#renombrado-múltiple-ctrlm) · [Varios cursores](#renombrar-con-varios-cursores) · [Medir](#medir)

## Teclas

`?` las muestra todas, con un filtro. Lo esencial:

| | |
|---|---|
| Tab, Intro, Retroceso | cambiar de panel, abrir, subir |
| Espacio, `+` `-` `*` | marcar, por patrón, invertir |
| ↑ ↓ (o `k` `j`) | mantenida, la flecha se detiene al final de la lista; otra pulsación pasa al otro extremo |
| F3 F4 F5 F6 F7 F8 | ver, editar, copiar, mover, carpeta, papelera |
| F2 / `r` | renombrar; con varios elementos marcados: un cursor en cada nombre, se escribe en todos |
| Ctrl+M | renombrado múltiple: fecha de la foto, contador, parte del nombre, sustitución… |
| `T` | papelera; botones Restaurar y Vaciar al final de la ruta |
| `f` | filtrar la lista en el sitio: búsqueda aproximada («pdj» encuentra Petit déjeuner), palabras en cualquier orden, una errata perdonada, mejores resultados primero |
| `F`, Alt+F7 | buscar por nombre y dentro de los archivos |
| `/` | ir a un nombre |
| Mayús+Intro, `O` | elegir el programa, según los openers de yazi |
| `y`, `m` | copiar, mover al otro panel; en la ventana de copia, Ctrl+Y o el botón izquierdo solo copia en memoria |
| `d` `D` `a` `x` `p` | papelera, eliminar, crear, cortar, pegar |
| Ctrl+Z | deshacer la última acción, y luego la anterior |
| `w`, `W` | cerrar la pestaña, tareas en curso |
| `g`, o doble clic en la pestaña | carpetas favoritas: ir a ellas, añadir o quitar la carpeta mostrada |
| `B`, Ctrl+Mayús+D | añadir la carpeta mostrada a los favoritos |
| `b e` | gestionar los favoritos: cambiar la letra, quitar |
| Icono arriba a la izquierda | todos los comandos, en menús cortos: un tema cada uno |
| F1, Ctrl+P | paleta: cualquier comando, favorito, ubicación o pestaña, con búsqueda aproximada |
| `1`–`9` | ubicaciones: ir al soltar, mantener para guardar |
| `o`, `M`, `R` | ordenar, «Equipo» (discos, montajes, red), rsync |
| `t` | nueva pestaña de terminal, en la carpeta mostrada |
| `q` o Ctrl+Q, Ctrl+T, `.` | vista previa, pestaña, archivos ocultos |
| Esc dos veces seguidas | salir (la primera cancela antes la selección, el filtro o la vista previa) |

El panel donde se detiene el ratón toma el foco, como las ventanas en Hyprland: se escribe donde se mira. Cruzarlo
sin detenerse no cambia nada, y tras un Tab el ratón inmóvil no interviene (ajuste `survol_actif`).

Un clic en una cabecera ordena, otro invierte: Nombre, Ext (y luego nombre),
Archivos, Tamaño, Modificado. Mayús+clic marca el intervalo,
o lo desmarca si sus dos extremos ya están marcados.

`=` compara en la misma ventana, con biomerge integrado (`crates/`): los dos
elementos marcados del panel, o uno de cada lado. Textos, carpetas, PDF, docx,
JSON; edición, tomar un bloque, Ctrl+S guarda, Esc vuelve. `Alt+=`
compara un archivo con su versión de git, o abre la fusión si está en conflicto.

En una carpeta, `q` muestra lo que pesa en ella, en anillos: cada anillo es un nivel más. Un clic en una porción o en
una línea de la lista entra en ella (o va al archivo), un clic en el centro sube. En «..», es la carpeta del panel.

«Mapa», encima de los anillos, o `Q`: la carpeta entera a toda ventana, un rectángulo por archivo, más grande cuanto más
pesa. El color indica la edad, del naranja (esta semana) al azul (más de tres años): un gran rectángulo azul es un archivo grande
y olvidado. `T` colorea por tipo, y un clic en la leyenda deja un solo color.

- Un clic entra un nivel, sobre el nombre de una carpeta directamente en ella; `←` o la ruta sube; Intro muestra el elemento en el panel; Esc cierra.
- Clic derecho o Espacio marca, de una carpeta a otra; se muestra el total por liberar, y Supr lo envía todo a la papelera, tras confirmar.
- Lo que es demasiado pequeño para verse se agrupa («340 más»). La edad de una carpeta dibujada de un bloque es la media de sus archivos, o su propia fecha.

`F3` y la vista previa `q` muestran las páginas de los PDF (poppler) y las imágenes:
Ctrl+rueda amplía bajo el puntero, y se desplaza o se arrastra en ambos sentidos.
De una imagen a otra, la anterior permanece hasta que la siguiente está lista; las vecinas en la
lista se preparan de antemano (tres en el sentido de la marcha, una detrás, unos 256 MB como máximo) y las fotos se
enderezan según su orientación EXIF. Un JPEG solo se decodifica con la finura útil (libjpeg-turbo, si está), y luego
se reduce con Magic Kernel Sharp; la finura completa solo se calcula al ampliar.

Clic derecho sobre JPEG o PNG: «Girar a la izquierda» o «Girar a la derecha», guardado sin pérdida. De un JPEG solo cambia
la orientación anotada (EXIF), sin recomprimirlo; un PNG conserva todos sus píxeles, su paleta y sus metadatos.

Un libro de Excel (`.xlsx`) se abre como tabla: números, fechas y monedas con su formato, títulos que se quedan arriba,
hojas abajo (Ctrl+Re Pág / Av Pág). Las primeras filas aparecen enseguida mientras se lee el resto, hasta diez millones de
celdas por hoja. Un documento (`.docx`, `.odt`) conserva títulos, negrita, listas y tablas, y se ajusta al ancho de la vista
previa; sus imágenes solo se mencionan. `/` busca en ambos, `n` y `p` van al siguiente y al anterior.

Los demás archivos tienen su ficha: vídeo (imagen, tira de seis vistas para recorrer, pistas y subtítulos), sonido
(carátula, onda, etiquetas), archivo comprimido (contenido), programa (bibliotecas), tipo de letra (muestra), base SQLite (tablas),
hoja de cálculo OpenDocument, presentación, libro. Un binario desconocido muestra su tipo y sus primeros bytes. ffmpeg, readelf, sqlite3,
bsdtar y `file` se usan si están. Los vídeos y canciones vecinos se preparan de antemano, como las imágenes.

En F3: `+` `-` `0` para el zoom, `←` `→` para las vistas de un vídeo, `t` para el texto de un PDF o de un documento, el detalle de un libro o de una
ficha (`t` otra vez para volver), `h` para los bytes.

## Terminales

`t` abre un terminal en una pestaña. Todo lo que se escribe va al programa, salvo:

| Tecla | Efecto |
|---|---|
| Ctrl+Tab, Ctrl+Mayús+Tab | pestaña siguiente, anterior |
| Ctrl+Mayús+← → | cambiar de panel |
| Ctrl+Mayús+T, Ctrl+Mayús+W | terminal nuevo en la misma pestaña, cerrar este |
| Ctrl+Mayús+↓ ↑ | terminal siguiente, anterior en la pestaña |
| Ctrl+Mayús+R, o doble clic en la pestaña | renombrar (vacío: título automático) |
| Ctrl+C | interrumpir |
| Super+C | copiar la selección |
| Ctrl+V, Super+V | pegar; una imagen se deja al programa (Claude) |
| Ctrl+Mayús+C, Ctrl+Mayús+V | copiar, pegar; seleccionar con el ratón también copia |
| F1, Ctrl+Mayús+P | paleta (Ctrl+P va al programa) |
| Mayús+Re Pág / Av Pág | recorrer el historial |

### Varios terminales en una pestaña

A partir de dos terminales, una segunda fila los muestra todos: un clic enseña uno, `+` añade otro, y los demás
siguen en marcha. La pestaña lleva el nombre del proyecto (el repositorio git del primero; doble clic para elegir
otro), cuántos hay, y el icono del Claude más urgente. Su cruz cierra todo el grupo.
`t` desde una carpeta sigue abriendo una pestaña aparte. El menú Terminal y la paleta también unen una pestaña
con la pestaña de terminal vecina, o llevan un terminal a su propia pestaña.

Cuando Claude está en marcha, el icono pasa a ser el suyo, y su color dice si hay que ir:

| Color | Claude | ¿Ir? |
|---|---|---|
| rojo | espera una respuesta o un permiso | sí |
| verde | ha terminado, y no se ha leído | sí |
| amarillo | trabaja, tareas de fondo incluidas | no |
| naranja | está leído, o no ha empezado nada | no |

El verde pasa a naranja tras 2 s en pantalla (`lecture_claude`) o en cuanto se
le escribe. Al pasar sobre la pestaña: el permiso pedido, o lo que sigue en marcha.
Claude anuncia él mismo su estado (OSC 7501, Claude Code 2.1.295 o posterior); para
una versión más antigua, se deduce de la pantalla.

Un carácter ausente de los tipos de letra habituales se busca una vez, con fontconfig,
en todos los instalados. Los emojis vienen de Noto Color Emoji.
Sin ligaduras: `=>` o `!=` siguen siendo dos signos, y lo escrito no se redibuja.

Cerrar la ventana deja los terminales en marcha: un pequeño proceso
(`archcmd-guard`) los mantiene, y vuelven al abrirla de nuevo.
Cerrar una pestaña detiene su terminal.
Si `XDG_RUNTIME_DIR` no es `/run/user/<uid>` (una prueba aparte), no queda nada
tras el cierre; `ARCHCMD_GARDER=1` los conserva de todos modos.

El historial se guarda de forma compacta en cuanto la salida se calma:
10 000 líneas ocupan de 2 a 4 MB en vez de 20.

Dos bibliotecas están copiadas en `crates/` con pequeños cambios,
señalados en francés en el código:

- `alacritty_terminal` 0.26.0: líneas de historial compactas (`grid/row.rs`,
  `term/pack.rs`);
- `eframe` 0.38.1: solo se redibuja el rectángulo que ha cambiado, y una imagen
  idéntica no se envía (`native/damage.rs`). Una tecla mantenida se señala como tal. Una pulsación o una salida de terminal no vuelve a pasar por
  la interfaz: `App::shortcut` (`src/app.rs`) solo rehace el terminal, y una
  imagen completa sigue como máximo 0,5 s después. `cargo run --features verif`
  redibuja todo tras cada imagen parcial y señala cualquier píxel distinto.

## Archivos comprimidos

La vista previa (`q`) funciona también dentro de un archivo comprimido: solo se extrae el archivo bajo el cursor, en una carpeta temporal que luego se borra. Por encima de 200 MB, hay que pedirlo con F3.

Intro abre un archivo comprimido como una carpeta, incluso anidado: zip, 7z, rar, tar y
sus variantes comprimidas, iso, deb, rpm, cab, cpio, wim, squashfs, dmg, lzh, arj…
Un archivo comprimido solo (`journal.gz`, .zst, .xz, .bz2, .lz4, .lzma, .br, .Z)
se abre igual y muestra el archivo que contiene.

En los zip, 7z y tar (.gz, .zst, .xz, .bz2) se puede añadir, eliminar,
renombrar, crear y editar un archivo; el comprimido se reescribe al lado y luego
se sustituye de una vez. Los demás formatos y los anidados son de
solo lectura. Herramientas: bsdtar y bsdcat (libarchive), 7z, brotli.

`C` o Alt+F5 comprime: formato por la extensión o los botones, nivel, un
comprimido por elemento (`*.7z`). `E` extrae en el sitio, cada uno en su
carpeta, sin sobrescribir nada; `u`, `U` o Alt+F9 extrae al otro panel.

## Memoria del sistema

Ctrl+Mayús+M, la paleta o el menú Herramientas. La ventana da la RAM total, usada,
realmente usada, reservada al sistema y disponible, y la reparte en grupos sin
contar nada dos veces: aplicaciones, Omarchy (con la barra Quickshell), escritorio, Docker,
servicios, archivos temporales, swap, memoria de vídeo, núcleo, caché recuperable. Intro o un clic
abre un grupo; el botón al final de una línea libera, siempre tras confirmar:

- aplicaciones: las ventanas se cierran como a mano; «Forzar» si alguna se resiste;
- barra de Omarchy, servicios personales y algunos servicios del sistema: reiniciados;
- Docker: un contenedor, o todo el motor;
- `/tmp`: lo que es tuyo, que nada usa y que nada ha tocado desde hace un día;
- swap y caché de disco: vaciados.

Lo que afecta al sistema pide la contraseña (`sudo`, no se conserva). Cerrada, la ventana
no cuesta nada: ningún proceso ni medición de fondo; en segundo plano, deja de medir.

## Red

Ctrl+Mayús+N, la paleta o el menú Herramientas. Arriba, los discos y recursos compartidos (routers como la Freebox, NAS, PC con Windows
o Samba); debajo, los demás dispositivos: nombre, tipo, marca, dirección, página web si la hay.
Intro abre un recurso; el nombre y la contraseña solo se piden si hacen falta, y van al
llavero del escritorio si «Recordar» está marcado. Un clic en un dispositivo copia su dirección.

- Un recurso abierto es una carpeta normal: favoritos, pestañas, copia, vista previa. Un favorito o una pestaña
  en un recurso cerrado se reconecta solo. «Desconectar» está al final de la barra de ruta y devuelve a la lista.
- `smb://servidor/recurso/carpeta` (o `\\servidor\recurso`) también se escribe en Ctrl+L.
- Los servidores de `~/.ssh/config` (y de `known_hosts`, si no está cifrado) están en esta ventana, y los de la configuración en
  «Equipo», bajo «Servidores SSH». Intro abre la carpeta personal del servidor, y todo funciona como en otro sitio. `ssh` hace la conexión: se aplican las claves, el agente, los puertos y
  los saltos de la configuración. Una huella desconocida se muestra antes de aceptarla; una huella que ha cambiado se rechaza.
  `sftp://nombre@servidor:puerto/carpeta` también se escribe en Ctrl+L. gvfs no crea enlaces simbólicos ahí.
- En «Servidores SSH», F7 crea una conexión, F4 modifica la del cursor (nombre, dirección, puerto, usuario, clave, contraseña), Mayús+F5 la clona con todas sus opciones y su contraseña, y Supr
  la quita, tras mostrar las líneas que se van. Todo va a `~/.ssh/config`, así que `ssh` también lo aprovecha; el resto del archivo no se toca, y `ssh` lo relee antes de sustituirlo.
- No hace falta clave: basta una contraseña, si el servidor la acepta. Va al llavero del escritorio, nunca a `~/.ssh/config`, donde
  `ssh` no la permite: en un terminal, `ssh` la seguirá pidiendo.
- Un `RemoteCommand` impide abrir las carpetas de un servidor. En la primera conexión, tres líneas añadidas al principio de `~/.ssh/config` lo levantan
  solo para ellas (OpenSSH 10 o posterior), y un mensaje lo dice: `ssh` en un terminal conserva su comando.
  Si empieza por «cd /carpeta», ahí se llega; si no, a la carpeta personal.
- No hay papelera en un recurso compartido: la eliminación es definitiva, y la ventana lo dice.
- La búsqueda se hace al abrir la ventana, solo en la red local: anuncios mDNS, un
  paquete vacío por dirección (510 como máximo), y los puertos 80, 443 y 445 de las que responden.

Herramientas: gvfs y gvfs-smb (montaje, sin permisos de administrador), smbclient, avahi, secret-tool, y hwdata para las marcas.

## Tamaños de las carpetas

Sin proceso residente. Una caché (`~/.cache/archcommander`), leída cuando hace falta sin
cargarla en memoria, da los tamaños
al instante; se vuelven a comprobar en segundo plano cuando la ventana está
activa, con menos frecuencia cuanto más larga es de recorrer la carpeta. Un archivo
con varios enlaces físicos cuenta en cada enlace.

`archcommander --frames` señala toda imagen de más de 8,3 ms (120 Hz).

## Ajustes

`Ctrl+,` (o el icono de arriba a la izquierda, Herramientas) abre el editor: todos los ajustes, con
búsqueda, explicación y vuelta al valor predeterminado. Cada cambio se aplica al instante y se
escribe en `~/.config/archcommander/settings.json`, que solo contiene lo modificado. El
archivo también se puede editar a mano: se relee en cuanto se guarda. Un antiguo
`config.toml` se recupera en el primer inicio. Los colores siguen el
tema de Omarchy; los programas para abrir vienen de `yazi.toml`, y el
editor es el del sistema. Herramientas usadas si
están: 7z, bsdtar, wl-copy, zoxide, rsync, udisksctl.

## Idioma

Inglés de forma predeterminada. El francés y el español son el primer ajuste de `Ctrl+,` (`"langue": "es"` o `"fr"` en `settings.json`);
`archcommander --lang es` lo cambia para una sola vez. Números, tamaños y fechas siguen el idioma.

Las traducciones son archivos `.po` estándar (gettext), en [`lang/`](lang/). Un archivo puesto en `~/.config/archcommander/lang/` corrige una
traducción o añade un idioma, sin compilar nada: [instrucciones](lang/README.md) (en inglés).

## Equipo

El nivel por encima de `/`: subir una vez más (`←`, Retroceso, `..`), el icono al inicio de la ruta, o Alt+F1, Alt+F2, `M`. El panel muestra
el sistema, la carpeta personal, los discos montados o no con su espacio libre, los recursos de red (abiertos, o
conocidos por un favorito), los servidores SSH, reunidos en una sola línea, la red y la papelera. Intro abre, y monta o conecta si hace falta; los botones de
arriba siguen la línea: «Montar», «Expulsar», «Conectar», «Desconectar», «Vaciar la papelera». Un disco
conectado o retirado aparece o desaparece solo. Ningún comando de archivos actúa aquí.

## Carpetas especiales y permisos

- Al final de la barra de ruta: «Restaurar» y «Vaciar» en la papelera, «Expulsar» en `/run/media`, `/media` y `/mnt`, «Extraer todo» en un archivo comprimido.
- «Extraer aquí» (`E`, o Mayús+Intro sobre un comprimido) crea siempre una carpeta junto al comprimido; los zip de Windows con rutas en `\` se rehacen en carpetas, acentos incluidos.
- Lo que requiere permisos de administrador los pide (`sudo`) y sigue donde estaba: abrir una carpeta como `/boot`, ver, editar, copiar, mover, renombrar, crear, extraer, cambiar los permisos, eliminar.
- La contraseña no se guarda: lanza un segundo proceso, sin ventana, que actúa por el primero. «Administrador», al final de la barra de ruta, lo recuerda; un clic devuelve los permisos, igual que 5 minutos sin uso o el cierre de la ventana. Una eliminación siempre vuelve a pedir confirmación.
- Un archivo protegido se edita en una copia; una vez modificada, la ventana propone guardarla en su sitio, con sus permisos y su propietario. Lo que se saca de una carpeta protegida pertenece a quien posee la carpeta de destino.

- Una carpeta donde hay un disco montado (incluso más abajo) no se elimina, ni va a la papelera, ni se mueve a otro disco: su contenido se iría con ella. El mensaje dice cuál expulsar.
- Un traslado a otro disco conserva los originales hasta que el de destino lo ha escrito todo. Un original modificado entretanto, o cuya copia está incompleta, se queda en su sitio.
- El espacio se comprueba antes de copiar: si falta, una pregunta lo dice. Un disco que se llena detiene la copia al primer rechazo, conservando lo terminado.
- Dos copias hacia la misma memoria USB, el mismo disco duro o el mismo recurso van una tras otra; poner la primera en pausa deja pasar la siguiente.
- Pegar sigue siempre el portapapeles del sistema: un «cortar» olvidado no mueve nada si se ha copiado otra cosa después.
- Ctrl+Z deshace traslados, copias, creaciones, cambios de nombre, compresiones, extracciones y envíos a la papelera, del más reciente al más antiguo, hasta el cierre. No se destruye nada: lo creado va a la papelera, y un sitio vuelto a ocupar entretanto no se sobrescribe. En un recurso, sin papelera, una copia solo se elimina si sigue siendo idéntica a su original. Una eliminación definitiva, un archivo sustituido, un comprimido modificado o algo hecho como administrador no se deshacen (salvo un cambio de nombre), y el mensaje lo dice.
- Una notificación del escritorio avisa de una tarea larga terminada (5 s o más), fallida o que espera una respuesta, cuando la ventana no está activa (`notify-send`; ajuste `notifications`).
- Un archivo abierto desde un comprimido y modificado después de salir se recupera en el siguiente inicio, que propone actualizar el comprimido.

## Medir

- `--probe`: tiempo de arranque. `--frames`: imágenes de más de 8,3 ms y pérdidas de foco. `--waste`: imágenes redibujadas idénticas, y por quién.
- `--delays`: anota en `~/.local/state/archcommander/retards.txt` la etapa en que una pulsación en un terminal pierde tiempo (espera de una imagen, programa, pantalla). Solo duraciones, nunca lo que se escribe.
- `AC_SOURCE=carpeta AC_CIBLE=carpeta cargo test mesure_disque -- --ignored --nocapture`: copia y eliminación.
- `AC_SOURCE=carpeta AC_CIBLE=carpeta1:carpeta2 cargo test --release mesure_fils -- --ignored --nocapture`: copia y eliminación con 1 a 16 hilos. Elegido: 4 hacia btrfs, 8 en los demás, uno solo hacia una memoria USB, una tarjeta SD, un disco de platos o un recurso de red.
- `AC_PHOTO=imagen.jpg cargo test mesure_photo -- --ignored --nocapture`: decodificación y reducción de una foto.
- `./clean.sh`: elimina las compilaciones de prueba conservando lo necesario para relanzar `./run.sh` enseguida (`-n`: muestra sin eliminar nada).

## Pestañas

Todas las pestañas tienen la misma anchura, reducida solo cuando falta sitio; la cruz aparece al pasar el ratón. Doble clic: carpetas favoritas, o renombrar si es un terminal. Cuando ya no caben, se desplazan: flechas `‹` `›` a la derecha (mantener sigue) o la rueda sobre la barra. La pestaña activa siempre vuelve a la vista.

Arrastrar una pestaña la mueve, en su fila o al otro panel: las demás se apartan y un contorno de puntos muestra dónde caerá. Soltada en la lista del otro panel, se pone al final; un terminal soltado sobre otro terminal, o en el centro de su pestaña, se une a ella. Un terminal de un grupo se arrastra igual: en su fila para ordenarlo, a una fila de pestañas para darle la suya, o a otro terminal. Esc, o soltarla en su propio panel, la devuelve. Un terminal sigue en marcha. La única pestaña de un panel deja allí su carpeta.

## Renombrado múltiple (Ctrl+M)

Se escribe el nombre nuevo y se colocan piezas con un clic; otro clic las quita. Cada pestaña muestra el resultado en uno de los archivos:
modelos listos y últimos usados, parte del nombre (arrastrar sobre las letras), contador, fecha (de la foto, del archivo o de hoy), cámara y
dimensiones para las fotos, pista, título, artista y álbum para la música. Debajo: buscar y sustituir, mayúsculas, extensión, acentos, espacios.

Las fotos se leen directamente (EXIF, incluidos HEIC y RAW habituales), los vídeos y la música con `ffprobe`. Sin fecha de la foto, se toma la del
archivo y la línea pasa a amarillo. Dos nombres iguales se numeran. Ctrl+Z lo deshace todo.

Códigos, para escribirlos a mano (los mismos en todos los idiomas): `[N]` `[N2:5]` `[N-4:]` `[E]` `[e]` `[P]` `[C:inicio:paso:cifras]` `[prise:Y-M-D_h-m-s]` (fecha de la foto) `[fichier:…]` (del archivo) `[jour:…]` (de hoy)
`[appareil]` (cámara) `[objectif]` (objetivo) `[W]` `[H]` `[piste]` (pista) `[titre]` (título) `[artiste]` (artista) `[album]` (álbum).

## Renombrar con varios cursores

Los cursores se ponen al final de los nombres, antes de la extensión. Flechas, Ctrl+flechas, Inicio, Fin, Mayús para seleccionar, Ctrl+A, Ctrl+Z / Ctrl+Y; F2 selecciona el nombre y luego todo. Un clic pone todos los cursores en el mismo sitio. Un contador se escribe con «/», el único signo prohibido en un nombre: `/1` (1, 2, 3…), `/001`, `/100`, `/a` o `/A`; el resultado se muestra a la derecha al escribir. Si debe seguir una cifra, otro «/» cierra el contador: `/1/2024`. Pegar tantas líneas como nombres da una a cada uno. Intro o un clic en otra parte valida, Esc cancela; no se renombra nada mientras haya un nombre en rojo.

## Licencia

[MIT](LICENSE): libre para usar, copiar, modificar y compartir, también en el trabajo. Los iconos y bibliotecas de otros proyectos conservan [su licencia](assets/icons/LICENCES.md),
todas compatibles; el archivo para descargar las enumera en `THIRD-PARTY.txt`.
