# UADE Profes Bot

Bot de Discord que dice qué docentes dan cada comisión de UADE. Lo saca de los equipos de Teams: UADE crea un equipo por comisión (alias `Section_<número>`, nombre `580383 - 2026-2C - MAÑANA - MIE - PROGRAMACION III`) y los dueños de ese equipo son los docentes.

Está hecho en Rust para que consuma poco: corre con unos pocos MB de RAM.

## Comandos

| Comando | Qué hace |
|---|---|
| `/materia nombre:<materia> [periodo]` | Comisiones de la materia, con turno, día y docentes |
| `/profesor nombre:<apellido nombre> [periodo]` | Materias y comisiones que tiene a cargo un docente |
| `/codigo numero:<número>` | Docentes de una comisión por su número de equipo de Teams |
| `/vincular` | Solo operadores: inicia sesión de Microsoft por código |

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

En `deploy/` hay un servicio de systemd de ejemplo.

## Licencia

MIT. Ver [LICENSE](LICENSE).
