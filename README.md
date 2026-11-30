# UADE Profes Bot

Bot de Discord que dice qué docentes dan cada comisión de UADE. Lo saca de los equipos de Teams: UADE crea un equipo por comisión (alias `Section_<número>`, nombre `580383 - 2026-2C - MAÑANA - MIE - PROGRAMACION III`) y los dueños de ese equipo son los docentes.

Está hecho en Rust para que consuma poco: corre con unos pocos MB de RAM.

## Comandos

| Comando | Qué hace |
|---|---|
| `/materia nombre:<materia> [periodo]` | Comisiones de la materia, con turno, día y docentes |
| `/profesor nombre:<apellido nombre> [periodo]` | Materias y comisiones que tiene a cargo un docente |
| `/codigo numero:<número>` | Docentes de una comisión por su número de equipo de Teams |
| `/seguir materia:<materia>` | Una vez por día, a la misma hora en que lo pediste, avisa en ese canal si aparecieron equipos nuevos de la materia (y quién los da) o si no hubo novedades |
| `/seguimientos` | Las materias que seguís |
| `/dejar-de-seguir materia:<materia>` | Corta el aviso diario |
| `/vincular` | Solo operadores: inicia sesión de Microsoft por código |

Los seguimientos se guardan en `DATA_DIR/seguimientos.json`, así que sobreviven a los reinicios. Hasta 10 por persona. Si el bot no puede escribir en el canal, manda el aviso por mensaje privado.

`periodo` es opcional. Por defecto se usa el que corresponde a la fecha de la consulta: enero y febrero son el verano, de marzo a julio el 1er cuatrimestre y de agosto a diciembre el 2do. También acepta `2026-1C`, `2C`, `verano 2027` o `todos`.

Ojo: el número de comisión de Teams no es el número de clase que aparece en la página de inscripción. Y los equipos de un período aparecen cuando UADE los crea, normalmente meses antes de la cursada; para un período nuevo puede que todavía no haya datos.

## Cómo funciona el acceso a Teams

El bot consulta Microsoft Graph en modo lectura con la cuenta de UADE de quien lo opera, por medio del login por código (el mismo que usa Teams en otros dispositivos). Se guarda solo el refresh token, cifrado con AES-256-GCM y una clave local en `DATA_DIR`. No se guarda ninguna contraseña.

Todo lo que el bot responde es lo que esa cuenta ya puede ver en el directorio de UADE.

## Instalación

1. Creá una aplicación en el [portal de desarrolladores de Discord](https://discord.com/developers/applications), sacá el token del bot (pestaña Bot) e invitalo a tu servidor con los scopes `bot` y `applications.commands`. No necesita intents privilegiados.
2. Compilá:

   ```sh
   cargo build --release
   ```

3. Configurá las variables (ver `.env.example`):

   | Variable | Qué es |
   |---|---|
   | `DISCORD_TOKEN` | Token del bot |
   | `OPERADORES` | IDs de Discord que pueden usar `/vincular`, separados por coma |
   | `GUILD_ID` | Opcional. Registra los comandos solo en ese servidor (aparecen al instante) |
   | `DATA_DIR` | Opcional. Dónde guardar el token cifrado (por defecto `./data`) |

4. Levantalo y usá `/vincular` desde Discord para iniciar sesión con tu cuenta de UADE.

En `deploy/` hay un servicio de systemd de ejemplo y `set-token.sh`, que lee el token de Discord por la entrada estándar y lo guarda en `/etc/uade-profes-bot.env` sin que quede en el historial de la terminal:

```sh
read -rs T && echo "$T" | sudo deploy/set-token.sh
```

## Modo consola

El mismo binario responde sin Discord, útil para probar o para vincular la cuenta desde el servidor:

```sh
uade-profes-bot vincular
uade-profes-bot materia "Programacion III" [periodo]
uade-profes-bot profesor "Caceres Manuel" [periodo]
uade-profes-bot codigo 580383
```

Usa el mismo `DATA_DIR` que el servicio, así que corrélo con el mismo usuario (por ejemplo `sudo -u uade-profes env DATA_DIR=/var/lib/uade-profes-bot uade-profes-bot ...`).

## Actualizar

```sh
git pull
cargo build --release
sudo install -m 755 target/release/uade-profes-bot /usr/local/bin/
sudo systemctl restart uade-profes-bot
```

Compilar en release necesita alrededor de 2 GB de RAM; el bot en marcha usa menos de 10 MB.

## Límites

- Si Microsoft limita las consultas, el bot reintenta. Si igual no puede leer los docentes de una comisión, lo dice en la respuesta y no la guarda en caché.
- Las respuestas se guardan 30 minutos en memoria.

## Licencia

MIT. Ver [LICENSE](LICENSE).
