//! Acceso de solo lectura a Microsoft Graph con la cuenta UADE de quien opera
//! el bot. Login por código (device code) con el cliente público de Office.
//! Se guarda únicamente el refresh token, cifrado con una clave local.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
const SCOPE: &str = "https://graph.microsoft.com/.default offline_access";

#[derive(Debug)]
pub enum GraphError {
    SinSesion(String),
    Otro(String),
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphError::SinSesion(m) | GraphError::Otro(m) => f.write_str(m),
        }
    }
}

pub type Resultado<T> = Result<T, GraphError>;

fn otro<E: std::fmt::Display>(e: E) -> GraphError {
    GraphError::Otro(e.to_string())
}

pub struct Graph {
    http: reqwest::Client,
    auth: String,
    client_id: String,
    dir: PathBuf,
    token: Mutex<Option<(String, Instant)>>,
}

pub struct LoginPendiente {
    pub url: String,
    pub codigo: String,
    device_code: String,
    intervalo: u64,
    vence: Instant,
}

impl Graph {
    pub fn new(dir: PathBuf, tenant: &str, client_id: &str) -> Resultado<Self> {
        std::fs::create_dir_all(&dir).map_err(otro)?;
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(otro)?,
            auth: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0"),
            client_id: client_id.to_string(),
            dir,
            token: Mutex::new(None),
        })
    }

    fn clave(&self) -> Resultado<Vec<u8>> {
        let ruta = self.dir.join("clave.bin");
        if let Ok(k) = std::fs::read(&ruta) {
            if k.len() == 32 {
                return Ok(k);
            }
        }
        let k = Aes256Gcm::generate_key(OsRng).to_vec();
        escribir_privado(&ruta, &k)?;
        Ok(k)
    }

    fn guardar_refresh(&self, rt: &str) -> Resultado<()> {
        let clave = self.clave()?;
        let cifrador = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&clave));
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let datos = cifrador.encrypt(&nonce, rt.as_bytes()).map_err(|_| otro("no pude cifrar el token"))?;
        let mut salida = nonce.to_vec();
        salida.extend_from_slice(&datos);
        escribir_privado(&self.dir.join("token.enc"), &salida)
    }

    fn leer_refresh(&self) -> Option<String> {
        let b = std::fs::read(self.dir.join("token.enc")).ok()?;
        if b.len() < 13 {
            return None;
        }
        let clave = self.clave().ok()?;
        let cifrador = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&clave));
        let plano = cifrador.decrypt(Nonce::from_slice(&b[..12]), &b[12..]).ok()?;
        String::from_utf8(plano).ok()
    }

    pub fn hay_sesion(&self) -> bool {
        self.leer_refresh().is_some()
    }

    async fn post_form(&self, endpoint: &str, form: &[(&str, &str)]) -> Resultado<(u16, Value)> {
        let r = self
            .http
            .post(format!("{}/{}", self.auth, endpoint))
            .form(form)
            .send()
            .await
            .map_err(otro)?;
        let status = r.status().as_u16();
        Ok((status, r.json().await.unwrap_or(Value::Null)))
    }

    async fn access_token(&self) -> Resultado<String> {
        let mut guard = self.token.lock().await;
        if let Some((at, vence)) = guard.as_ref() {
            if vence.saturating_duration_since(Instant::now()) > Duration::from_secs(300) {
                return Ok(at.clone());
            }
        }
        let rt = self.leer_refresh().ok_or_else(|| {
            GraphError::SinSesion("El bot todavía no tiene sesión de Microsoft. Quien lo opera tiene que usar /vincular.".into())
        })?;
        let (status, body) = self
            .post_form(
                "token",
                &[("client_id", &self.client_id), ("grant_type", "refresh_token"), ("refresh_token", &rt), ("scope", SCOPE)],
            )
            .await?;
        if status != 200 {
            return Err(GraphError::SinSesion(format!(
                "Microsoft rechazó la sesión guardada ({}). Hay que volver a usar /vincular.",
                body["error"].as_str().unwrap_or("error")
            )));
        }
        if let Some(nuevo) = body["refresh_token"].as_str() {
            self.guardar_refresh(nuevo)?;
        }
        let at = body["access_token"].as_str().unwrap_or_default().to_string();
        let dura = body["expires_in"].as_u64().unwrap_or(3600);
        *guard = Some((at.clone(), Instant::now() + Duration::from_secs(dura)));
        Ok(at)
    }

    pub async fn iniciar_login(&self) -> Resultado<LoginPendiente> {
        let (status, body) = self.post_form("devicecode", &[("client_id", &self.client_id), ("scope", SCOPE)]).await?;
        if status != 200 {
            return Err(otro(format!("No pude iniciar el login: {}", body["error"].as_str().unwrap_or("error"))));
        }
        Ok(LoginPendiente {
            url: body["verification_uri"].as_str().unwrap_or("https://microsoft.com/devicelogin").to_string(),
            codigo: body["user_code"].as_str().unwrap_or_default().to_string(),
            device_code: body["device_code"].as_str().unwrap_or_default().to_string(),
            intervalo: body["interval"].as_u64().unwrap_or(5),
            vence: Instant::now() + Duration::from_secs(body["expires_in"].as_u64().unwrap_or(900)),
        })
    }

    pub async fn completar_login(&self, login: LoginPendiente) -> Resultado<()> {
        let mut intervalo = login.intervalo;
        while Instant::now() < login.vence {
            tokio::time::sleep(Duration::from_secs(intervalo)).await;
            let (status, body) = self
                .post_form(
                    "token",
                    &[
                        ("client_id", &self.client_id),
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                        ("device_code", &login.device_code),
                    ],
                )
                .await?;
            if status == 200 {
                self.guardar_refresh(body["refresh_token"].as_str().unwrap_or_default())?;
                let at = body["access_token"].as_str().unwrap_or_default().to_string();
                let dura = body["expires_in"].as_u64().unwrap_or(3600);
                *self.token.lock().await = Some((at, Instant::now() + Duration::from_secs(dura)));
                return Ok(());
            }
            match body["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => intervalo += 5,
                otro_error => return Err(otro(format!("Login cancelado: {}", otro_error.unwrap_or("error")))),
            }
        }
        Err(otro("El código venció sin que se complete el login."))
    }

    /// GET con reintentos ante 429/503. `ruta` es relativa a /v1.0 o una URL
    /// completa (nextLink). `avanzada` agrega ConsistencyLevel: eventual, que
    /// Graph exige para $search.
    pub async fn get(&self, ruta: &str, avanzada: bool) -> Resultado<Value> {
        let url = if ruta.starts_with("http") { ruta.to_string() } else { format!("{GRAPH}{ruta}") };
        for intento in 0u32.. {
            let mut req = self.http.get(&url).bearer_auth(self.access_token().await?);
            if avanzada {
                req = req.header("ConsistencyLevel", "eventual");
            }
            let r = req.send().await.map_err(otro)?;
            let status = r.status().as_u16();
            if (status == 429 || status == 503) && intento < 4 {
                esperar_reintento(r.headers(), intento).await;
                continue;
            }
            let body: Value = r.json().await.unwrap_or(Value::Null);
            if status >= 400 {
                return Err(otro(format!("Graph respondió {status}: {}", body["error"]["code"].as_str().unwrap_or(""))));
            }
            return Ok(body);
        }
        unreachable!()
    }

    /// Sigue los nextLink hasta `max_paginas`.
    pub async fn get_todo(&self, ruta: &str, avanzada: bool, max_paginas: usize) -> Resultado<Vec<Value>> {
        let mut items = Vec::new();
        let mut siguiente = Some(ruta.to_string());
        for _ in 0..max_paginas {
            let Some(actual) = siguiente.take() else { break };
            let body = self.get(&actual, avanzada).await?;
            if let Some(v) = body["value"].as_array() {
                items.extend(v.iter().cloned());
            }
            siguiente = body["@odata.nextLink"].as_str().map(str::to_string);
        }
        Ok(items)
    }

    /// Varios GET en tandas de 20 ($batch). Devuelve el cuerpo de cada uno en
    /// orden, o None si ese pedido falló.
    /// Los pedidos que Graph limita adentro de la tanda (429/5xx) se
    /// reintentan hasta tres veces.
    pub async fn batch(&self, rutas: &[String]) -> Resultado<Vec<Option<Value>>> {
        let mut salida: Vec<Option<Value>> = vec![None; rutas.len()];
        let mut pendientes: Vec<usize> = (0..rutas.len()).collect();
        for ronda in 0..4u32 {
            if pendientes.is_empty() {
                break;
            }
            if ronda > 0 {
                tokio::time::sleep(Duration::from_secs(2u64.pow(ronda))).await;
            }
            let lote: Vec<String> = pendientes.iter().map(|&i| rutas[i].clone()).collect();
            let respuestas = self.batch_una_vez(&lote).await?;
            let mut siguen = Vec::new();
            for (k, (status, cuerpo)) in respuestas.into_iter().enumerate() {
                let i = pendientes[k];
                if status == 200 {
                    salida[i] = cuerpo;
                } else if status == 429 || status >= 500 || status == 0 {
                    siguen.push(i);
                }
            }
            pendientes = siguen;
        }
        Ok(salida)
    }

    /// Una pasada de $batch: (status, cuerpo) por pedido, en orden. Status 0
    /// si la respuesta no vino.
    async fn batch_una_vez(&self, rutas: &[String]) -> Resultado<Vec<(u64, Option<Value>)>> {
        let mut salida = Vec::with_capacity(rutas.len());
        for tanda in rutas.chunks(20) {
            let pedidos: Vec<Value> = tanda
                .iter()
                .enumerate()
                .map(|(i, url)| json!({ "id": i.to_string(), "method": "GET", "url": url }))
                .collect();
            let mut respuestas = Value::Null;
            for intento in 0u32..5 {
                let r = self
                    .http
                    .post(format!("{GRAPH}/$batch"))
                    .bearer_auth(self.access_token().await?)
                    .json(&json!({ "requests": pedidos }))
                    .send()
                    .await
                    .map_err(otro)?;
                let status = r.status().as_u16();
                if (status == 429 || status == 503) && intento < 4 {
                    esperar_reintento(r.headers(), intento).await;
                    continue;
                }
                if status >= 400 {
                    return Err(otro(format!("Graph $batch respondió {status}")));
                }
                respuestas = r.json().await.map_err(otro)?;
                break;
            }
            let lista = respuestas["responses"].as_array().cloned().unwrap_or_default();
            for i in 0..tanda.len() {
                let id = i.to_string();
                let r = lista.iter().find(|x| x["id"].as_str() == Some(id.as_str()));
                salida.push(match r {
                    Some(x) => (x["status"].as_u64().unwrap_or(0), Some(x["body"].clone())),
                    None => (0, None),
                });
            }
        }
        Ok(salida)
    }
}

async fn esperar_reintento(headers: &reqwest::header::HeaderMap, intento: u32) {
    let segundos = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(2u64.pow(intento) * 2)
        .min(30);
    tokio::time::sleep(Duration::from_secs(segundos)).await;
}

fn escribir_privado(ruta: &std::path::Path, datos: &[u8]) -> Resultado<()> {
    std::fs::write(ruta, datos).map_err(otro)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(ruta, std::fs::Permissions::from_mode(0o600)).map_err(otro)?;
    }
    Ok(())
}
