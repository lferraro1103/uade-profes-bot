//! Bot de Discord que muestra qué docentes dan cada comisión de UADE,
//! leyendo los equipos de Teams con la cuenta de quien lo opera.

mod graph;
mod uade;

use chrono::{FixedOffset, NaiveDate, Utc};
use graph::{Graph, GraphError};
use serenity::all::{
    async_trait, Client, Command, CommandDataOptionValue, CommandInteraction, CommandOptionType, Context,
    CreateCommand, CreateCommandOption, EditInteractionResponse, EventHandler, GatewayIntents, GuildId,
    Interaction, Ready,
};
use std::collections::HashMap;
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
            let texto = match bot.responder(&cmd).await {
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
    let bot = Arc::new(Bot { graph, guild, operadores, cache: Mutex::new(HashMap::new()) });
    let mut cliente = Client::builder(token, GatewayIntents::empty())
        .event_handler(Handler(bot))
        .await
        .expect("no pude crear el cliente de Discord");
    if let Err(e) = cliente.start().await {
        eprintln!("el cliente de Discord terminó con error: {e}");
        std::process::exit(1);
    }
}
