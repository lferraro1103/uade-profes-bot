//! Bot de Discord que muestra qué docentes dan cada comisión de UADE,
//! leyendo los equipos de Teams con la cuenta de quien lo opera.

mod graph;
mod seguimiento;
mod uade;

use chrono::{FixedOffset, NaiveDate, Utc};
use graph::{Graph, GraphError};
use seguimiento::{Seguimiento, Seguimientos};
use serenity::all::{
    async_trait, ChannelId, Client, Command, CommandDataOptionValue, CommandInteraction, CommandOptionType, Context,
    CreateAllowedMentions, CreateCommand, CreateCommandOption, CreateMessage, EditInteractionResponse, EventHandler,
    GatewayIntents, GuildId, Http, Interaction, Ready, UserId,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uade::Periodo;

const CACHE_TTL: Duration = Duration::from_secs(30 * 60);

struct Bot {
    graph: Arc<Graph>,
    guild: Option<GuildId>,
    operadores: Vec<u64>,
    cache: Mutex<HashMap<String, (Instant, String)>>,
    seguimientos: Seguimientos,
    /// Seguimientos que se están revisando ahora (usuario|materia).
    en_curso: Mutex<HashSet<String>>,
    programado: AtomicBool,
}

fn ahora_unix() -> i64 {
    Utc::now().timestamp()
}

/// "HH:MM" en hora argentina.
fn hora_ar(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.with_timezone(&FixedOffset::west_opt(3 * 3600).unwrap()).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn hoy() -> NaiveDate {
    // Argentina, UTC-3 sin horario de verano.
    Utc::now().with_timezone(&FixedOffset::west_opt(3 * 3600).unwrap()).date_naive()
}

fn opcion(cmd: &CommandInteraction, nombre: &str) -> String {
    cmd.data
        .options
        .iter()
        .find(|o| o.name == nombre)
        .and_then(|o| match &o.value {
            CommandDataOptionValue::String(s) => Some(s.trim().to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn comandos() -> Vec<CreateCommand> {
    let periodo = || {
        CreateCommandOption::new(
            CommandOptionType::String,
            "periodo",
            "Por defecto el que corresponde a hoy. Ej: 2026-1C, verano 2027, todos",
        )
        .required(false)
    };
    vec![
        CreateCommand::new("materia")
            .description("Comisiones de una materia y quién da cada una")
            .add_option(CreateCommandOption::new(CommandOptionType::String, "nombre", "Ej: Programacion III").required(true))
            .add_option(periodo()),
        CreateCommand::new("profesor")
            .description("Qué materias y comisiones da un docente")
            .add_option(
                CreateCommandOption::new(CommandOptionType::String, "nombre", "Apellido y, si podés, nombre. Ej: Caceres Manuel")
                    .required(true),
            )
            .add_option(periodo()),
        CreateCommand::new("codigo")
            .description("Docentes de una comisión por su número de equipo de Teams")
            .add_option(CreateCommandOption::new(CommandOptionType::String, "numero", "Ej: 580383").required(true)),
        CreateCommand::new("seguir")
            .description("Una vez por día, a esta misma hora, te aviso si aparecen equipos nuevos de una materia")
            .add_option(CreateCommandOption::new(CommandOptionType::String, "materia", "Ej: Programacion III").required(true)),
        CreateCommand::new("seguimientos").description("Las materias que estás siguiendo"),
        CreateCommand::new("dejar-de-seguir")
            .description("Dejar de recibir el aviso diario de una materia")
            .add_option(
                CreateCommandOption::new(CommandOptionType::String, "materia", "La misma que pusiste en /seguir").required(true),
            ),
        CreateCommand::new("vincular").description("[Operador] Iniciar sesión de Microsoft para que el bot pueda consultar Teams"),
    ]
}

impl Bot {
    async fn cacheado(&self, clave: &str) -> Option<String> {
        let cache = self.cache.lock().await;
        cache.get(clave).filter(|(t, _)| t.elapsed() < CACHE_TTL).map(|(_, v)| v.clone())
    }

    async fn guardar(&self, clave: String, texto: String) {
        let mut cache = self.cache.lock().await;
        cache.retain(|_, (t, _)| t.elapsed() < CACHE_TTL);
        cache.insert(clave, (Instant::now(), texto));
    }

    async fn responder(&self, cmd: &CommandInteraction) -> Result<String, GraphError> {
        let nombre = cmd.data.name.as_str();
        let consulta = if nombre == "codigo" { opcion(cmd, "numero") } else { opcion(cmd, "nombre") };
        let texto_periodo = opcion(cmd, "periodo");
        let clave = format!("{nombre}|{}|{}|{}", uade::plegar(&consulta), uade::plegar(&texto_periodo), hoy());
        if let Some(t) = self.cacheado(&clave).await {
            return Ok(t);
        }
        let texto = consultar(&self.graph, nombre, &consulta, &texto_periodo).await?;
        if !texto.contains(uade::AVISO_INCOMPLETO) {
            self.guardar(clave, texto.clone()).await;
        }
        Ok(texto)
    }

    /// /seguir, /seguimientos y /dejar-de-seguir.
    async fn seguimiento(&self, cmd: &CommandInteraction) -> Result<String, GraphError> {
        let usuario = cmd.user.id.get();
        let materia = opcion(cmd, "materia");
        match cmd.data.name.as_str() {
            "seguir" => {
                if uade::plegar(&materia).trim().is_empty() {
                    return Ok("Decime qué materia seguir.".into());
                }
                let equipos = seguimiento::equipos(&self.graph, &materia).await?;
                let proximo = ahora_unix() + seguimiento::DIA;
                let nuevo = Seguimiento {
                    usuario,
                    canal: cmd.channel_id.get(),
                    materia: materia.clone(),
                    proximo,
                    vistos: seguimiento::numeros(&equipos),
                };
                if let Err(m) = self.seguimientos.agregar(nuevo).await {
                    return Ok(m);
                }
                let estado = if equipos.is_empty() {
                    "Hoy no hay ningún equipo con ese nombre: revisá que esté bien escrito. Si aparece, te aviso igual.".to_string()
                } else {
                    format!("Hoy hay {} equipos ({}).", equipos.len(), seguimiento::resumen_periodos(&equipos))
                };
                Ok(format!(
                    "Listo: todos los días a las {} te aviso acá si aparecen equipos nuevos de **{materia}** en Teams. {estado}",
                    hora_ar(proximo)
                ))
            }
            "seguimientos" => {
                let lista = self.seguimientos.de_usuario(usuario).await;
                if lista.is_empty() {
                    return Ok("No estás siguiendo ninguna materia. Usá /seguir.".into());
                }
                let lineas: Vec<String> = lista
                    .iter()
                    .map(|s| {
                        format!(
                            "**{}**: todos los días a las {} en <#{}> ({} equipos vistos)",
                            s.materia,
                            hora_ar(s.proximo),
                            s.canal,
                            s.vistos.len()
                        )
                    })
                    .collect();
                Ok(format!("Materias que seguís:\n{}", lineas.join("\n")))
            }
            _ => Ok(if self.seguimientos.quitar(usuario, &materia).await {
                format!("Listo, ya no te aviso de **{materia}**.")
            } else {
                format!("No estabas siguiendo **{materia}**. Fijate el nombre exacto con /seguimientos.")
            }),
        }
    }

    /// Revisa un seguimiento vencido, avisa y fija la próxima revisión a la
    /// misma hora del día siguiente. Ante una falla de Graph reintenta hasta
    /// cuatro veces, cada 15 minutos, antes de avisar que no pudo.
    async fn revisar(&self, http: &Http, seg: Seguimiento) {
        let mut texto = None;
        let mut vistos = Default::default();
        for intento in 0..4 {
            match seguimiento::equipos(&self.graph, &seg.materia).await {
                Ok(equipos) => {
                    let nuevos: Vec<_> = equipos.iter().filter(|s| !seg.vistos.contains(&s.numero)).cloned().collect();
                    let nuevos = match uade::con_docentes(&self.graph, nuevos.clone()).await {
                        Ok(n) => n,
                        Err(_) => nuevos.into_iter().map(|s| (s, vec![uade::NO_LEIDO.to_string()])).collect(),
                    };
                    texto = Some(seguimiento::texto_revision(seg.usuario, &seg.materia, &nuevos, equipos.len()));
                    vistos = seguimiento::numeros(&equipos);
                    break;
                }
                Err(GraphError::SinSesion(m)) => {
                    texto = Some(format!("<@{}> No pude revisar **{}** hoy: {m}", seg.usuario, seg.materia));
                    break;
                }
                Err(GraphError::Otro(m)) => {
                    eprintln!("seguimiento de {} falló (intento {}): {m}", seg.materia, intento + 1);
                    if intento < 3 {
                        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
                    }
                }
            }
        }
        let texto = texto.unwrap_or_else(|| {
            format!("<@{}> No pude consultar Teams para revisar **{}** hoy. Mañana lo intento de nuevo.", seg.usuario, seg.materia)
        });
        // Con o sin éxito, la próxima revisión es mañana a la misma hora.
        self.seguimientos.actualizar(&seg, &vistos, seguimiento::siguiente(seg.proximo, ahora_unix())).await;
        enviar(http, seg.canal, seg.usuario, &texto).await;
    }

    async fn vincular(&self, ctx: &Context, cmd: &CommandInteraction) {
        if let Err(e) = cmd.defer_ephemeral(&ctx.http).await {
            eprintln!("no pude diferir /vincular: {e}");
            return;
        }
        if !self.operadores.contains(&cmd.user.id.get()) {
            let _ = cmd
                .edit_response(&ctx.http, EditInteractionResponse::new().content("Solo quien opera el bot puede vincular la cuenta de Microsoft."))
                .await;
            return;
        }
        let login = match self.graph.iniciar_login().await {
            Ok(l) => l,
            Err(e) => {
                let _ = cmd.edit_response(&ctx.http, EditInteractionResponse::new().content(e.to_string())).await;
                return;
            }
        };
        let aviso = format!(
            "Entrá a {} e ingresá el código **{}** con tu cuenta de UADE. El bot solo lee: busca equipos y sus dueños.",
            login.url, login.codigo
        );
        let _ = cmd.edit_response(&ctx.http, EditInteractionResponse::new().content(&aviso)).await;
        let final_ = match self.graph.completar_login(login).await {
            Ok(()) => {
                self.cache.lock().await.clear();
                "Listo, el bot quedó vinculado a tu cuenta de Microsoft.".to_string()
            }
            Err(e) => e.to_string(),
        };
        let _ = cmd.edit_response(&ctx.http, EditInteractionResponse::new().content(final_)).await;
    }
}

struct Handler(Arc<Bot>);

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        println!("conectado como {}", ready.user.name);
        let resultado = match self.0.guild {
            Some(g) => g.set_commands(&ctx.http, comandos()).await.map(|_| ()),
            None => Command::set_global_commands(&ctx.http, comandos()).await.map(|_| ()),
        };
        if let Err(e) = resultado {
            eprintln!("no pude registrar los comandos: {e}");
        }
        if !self.0.graph.hay_sesion() {
            println!("sin sesión de Microsoft: usá /vincular");
        }
        // ready se repite en cada reconexión: el temporizador se arranca una vez.
        if !self.0.programado.swap(true, Ordering::SeqCst) {
            let bot = self.0.clone();
            let http = ctx.http.clone();
            tokio::spawn(async move {
                loop {
                    for seg in bot.seguimientos.vencidos(ahora_unix()).await {
                        let clave = format!("{}|{}", seg.usuario, seg.materia);
                        if !bot.en_curso.lock().await.insert(clave.clone()) {
                            continue;
                        }
                        let bot = bot.clone();
                        let http = http.clone();
                        tokio::spawn(async move {
                            bot.revisar(&http, seg).await;
                            bot.en_curso.lock().await.remove(&clave);
                        });
                    }
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(cmd) = interaction else { return };
        let bot = self.0.clone();
        tokio::spawn(async move {
            if cmd.data.name == "vincular" {
                bot.vincular(&ctx, &cmd).await;
                return;
            }
            if let Err(e) = cmd.defer(&ctx.http).await {
                eprintln!("no pude diferir /{}: {e}", cmd.data.name);
                return;
            }
            let resultado = match cmd.data.name.as_str() {
                "seguir" | "seguimientos" | "dejar-de-seguir" => bot.seguimiento(&cmd).await,
                _ => bot.responder(&cmd).await,
            };
            let texto = match resultado {
                Ok(t) => t,
                Err(GraphError::SinSesion(m)) => m,
                Err(GraphError::Otro(m)) => {
                    eprintln!("/{} falló: {m}", cmd.data.name);
                    "No pude consultar Teams ahora. Probá de nuevo en un rato.".to_string()
                }
            };
            if let Err(e) = cmd.edit_response(&ctx.http, EditInteractionResponse::new().content(texto)).await {
                eprintln!("no pude responder /{}: {e}", cmd.data.name);
            }
        });
    }
}

/// Manda un mensaje al canal, mencionando solo a ese usuario. Si el bot no
/// puede escribir ahí, se lo manda por mensaje privado.
async fn enviar(http: &Http, canal: u64, usuario: u64, texto: &str) {
    let mensaje = || {
        CreateMessage::new()
            .content(texto)
            .allowed_mentions(CreateAllowedMentions::new().users(vec![UserId::new(usuario)]))
    };
    if ChannelId::new(canal).send_message(http, mensaje()).await.is_ok() {
        return;
    }
    let privado = match UserId::new(usuario).create_dm_channel(http).await {
        Ok(c) => c.send_message(http, mensaje()).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = privado {
        eprintln!("no pude avisarle a {usuario}: {e}");
    }
}

/// Resuelve una consulta y devuelve el texto de respuesta. La usan los
/// comandos de Discord y el modo consola.
async fn consultar(graph: &Graph, comando: &str, consulta: &str, texto_periodo: &str) -> Result<String, GraphError> {
    let Some(periodo) = Periodo::parsear(texto_periodo, hoy()) else {
        return Ok(format!("No entendí el período `{texto_periodo}`. Usá algo como `2026-1C`, `2C`, `verano 2027` o `todos`."));
    };
    Ok(match comando {
        "materia" => {
            let res = uade::por_materia(graph, consulta, &periodo).await?;
            uade::texto_materia(consulta, &periodo, &res)
        }
        "profesor" => {
            let res = uade::por_profesor(graph, consulta).await?;
            uade::texto_profesor(consulta, &periodo, &res)
        }
        "codigo" => {
            let res = uade::por_codigo(graph, consulta).await?;
            uade::texto_codigo(consulta, res.as_ref())
        }
        _ => "Comando desconocido.".into(),
    })
}

/// Modo consola, para operar sin Discord:
///   uade-profes-bot vincular
///   uade-profes-bot materia|profesor|codigo "<texto>" [periodo]
async fn consola(graph: &Graph, args: &[String]) -> i32 {
    match args[0].as_str() {
        "vincular" => {
            let login = match graph.iniciar_login().await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            };
            println!("Entrá a {} e ingresá el código {} con tu cuenta de UADE.", login.url, login.codigo);
            match graph.completar_login(login).await {
                Ok(()) => {
                    println!("Listo, sesión guardada.");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        comando @ ("materia" | "profesor" | "codigo") if args.len() >= 2 => {
            let periodo = args.get(2).map(String::as_str).unwrap_or("");
            match consultar(graph, comando, &args[1], periodo).await {
                Ok(t) => {
                    println!("{t}");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("Uso: uade-profes-bot [vincular | materia|profesor|codigo \"<texto>\" [periodo]]");
            2
        }
    }
}

fn requerida(nombre: &str) -> String {
    std::env::var(nombre).unwrap_or_else(|_| {
        eprintln!("falta la variable de entorno {nombre}");
        std::process::exit(2);
    })
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into());
    let tenant = std::env::var("UADE_TENANT_ID").unwrap_or_else(|_| "344979d0-d31d-4c57-8ba0-491aff4acaed".into());
    let client_id = std::env::var("UADE_CLIENT_ID").unwrap_or_else(|_| "d3590ed6-52b3-4102-aeff-aad2292ab01c".into());

    let seguimientos = Seguimientos::cargar(std::path::Path::new(&dir));
    let graph = match Graph::new(dir.into(), &tenant, &client_id) {
        Ok(g) => Arc::new(g),
        Err(e) => {
            eprintln!("no pude preparar el acceso a Graph: {e}");
            std::process::exit(1);
        }
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(consola(&graph, &args).await);
    }

    let token = requerida("DISCORD_TOKEN");
    let operadores: Vec<u64> = requerida("OPERADORES")
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let guild = std::env::var("GUILD_ID").ok().and_then(|g| g.trim().parse::<u64>().ok()).map(GuildId::new);
    let bot = Arc::new(Bot {
        graph,
        guild,
        operadores,
        cache: Mutex::new(HashMap::new()),
        seguimientos,
        en_curso: Mutex::new(HashSet::new()),
        programado: AtomicBool::new(false),
    });
    let mut cliente = Client::builder(token, GatewayIntents::empty())
        .event_handler(Handler(bot))
        .await
        .expect("no pude crear el cliente de Discord");
    if let Err(e) = cliente.start().await {
        eprintln!("el cliente de Discord terminó con error: {e}");
        std::process::exit(1);
    }
}
