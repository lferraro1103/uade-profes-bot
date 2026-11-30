//! Consultas sobre los equipos de Teams de las comisiones de UADE.
//!
//! UADE crea un equipo por comisión de forma automática (School Data Sync):
//! su alias es `Section_<número>` y su nombre sigue el formato
//! `580383 - 2026-2C - MAÑANA - MIE - PROGRAMACION III`. Los dueños del
//! equipo son los docentes de la comisión (más alguna cuenta de sistema).

use crate::graph::{Graph, Resultado};
use chrono::{Datelike, NaiveDate};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Seccion {
    pub id: String,
    pub numero: String,
    pub periodo: String,
    pub turno: String,
    pub dia: String,
    pub materia: String,
}

impl Seccion {
    /// Arma una sección desde un grupo de Graph. Devuelve None si el grupo
    /// no es el equipo de una comisión.
    pub fn desde_grupo(g: &Value) -> Option<Seccion> {
        let alias = g["mailNickname"].as_str()?;
        let numero = alias.strip_prefix("Section_")?.to_string();
        let nombre = g["displayName"].as_str().unwrap_or_default();
        Some(Seccion::desde_nombre(g["id"].as_str().unwrap_or_default(), &numero, nombre))
    }

    /// Formato habitual: `580383 - 2026-2C - MAÑANA - MIE - PROGRAMACION III`.
    /// También aparecen variantes como `592786 - 2027- - SIN AULA - ONLINE -
    /// VIE - SIA-FACE/FARU` o días combinados (`LUN_MAR_MIE_JUE`), así que se
    /// ubica el día y se toma el turno antes y la materia después.
    pub fn desde_nombre(id: &str, numero: &str, nombre: &str) -> Seccion {
        let partes: Vec<&str> = nombre.split(" - ").map(str::trim).filter(|p| !p.is_empty()).collect();
        let mut seccion = Seccion {
            id: id.to_string(),
            numero: numero.to_string(),
            periodo: String::new(),
            turno: String::new(),
            dia: String::new(),
            materia: nombre.trim().to_string(),
        };
        if partes.len() < 4 {
            return seccion;
        }
        seccion.periodo = partes[1].trim_end_matches('-').trim().to_string();
        let i_dia = (2..partes.len() - 1).find(|&i| es_dia(partes[i])).unwrap_or(3.min(partes.len() - 2));
        seccion.dia = partes[i_dia].to_string();
        seccion.turno = if i_dia > 2 { partes[i_dia - 1].to_string() } else { String::new() };
        seccion.materia = partes[i_dia + 1..].join(" - ");
        seccion
    }
}

/// Un período a buscar: un cuatrimestre puntual, el verano de un año, o todos.
#[derive(Clone, Debug, PartialEq)]
pub enum Periodo {
    Cuatrimestre(i32, u8),
    Verano(i32),
    Todos,
}

impl Periodo {
    /// El período que corresponde a una fecha: enero y febrero son el verano,
    /// de marzo a julio el 1er cuatrimestre y de agosto a diciembre el 2do.
    pub fn para_fecha(fecha: NaiveDate) -> Periodo {
        match fecha.month() {
            1 | 2 => Periodo::Verano(fecha.year()),
            3..=7 => Periodo::Cuatrimestre(fecha.year(), 1),
            _ => Periodo::Cuatrimestre(fecha.year(), 2),
        }
    }

    /// Interpreta lo que escribe el usuario: "2026-1C", "1c 2026", "2C",
    /// "verano", "verano 2027", "todos". Lo que falte sale de `hoy`.
    pub fn parsear(texto: &str, hoy: NaiveDate) -> Option<Periodo> {
        let t = plegar(texto);
        if t.trim().is_empty() {
            return Some(Periodo::para_fecha(hoy));
        }
        if t.contains("todo") {
            return Some(Periodo::Todos);
        }
        let anio = t
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| s.len() == 4)
            .find_map(|s| s.parse::<i32>().ok());
        if t.contains("ver") {
            let anio = anio.unwrap_or(if hoy.month() >= 8 { hoy.year() + 1 } else { hoy.year() });
            return Some(Periodo::Verano(anio));
        }
        let anio = anio.unwrap_or(hoy.year());
        if t.contains("1c") || t.contains("1er") || t.contains("primer") {
            return Some(Periodo::Cuatrimestre(anio, 1));
        }
        if t.contains("2c") || t.contains("2do") || t.contains("segundo") {
            return Some(Periodo::Cuatrimestre(anio, 2));
        }
        None
    }

    /// UADE nombra los períodos `2026-1C`, `2026-2C`, `2026-VERANO` y
    /// `2026-ANUAL`. Las materias anuales cuentan en los dos cuatrimestres.
    pub fn incluye(&self, periodo_equipo: &str) -> bool {
        let p = periodo_equipo.trim().to_uppercase();
        match self {
            Periodo::Todos => true,
            Periodo::Cuatrimestre(a, n) => p == format!("{a}-{n}C") || p == format!("{a}-ANUAL"),
            Periodo::Verano(a) => p.starts_with(&a.to_string()) && p.contains("VER"),
        }
    }

    pub fn etiqueta(&self) -> String {
        match self {
            Periodo::Cuatrimestre(a, n) => format!("{a}-{n}C"),
            Periodo::Verano(a) => format!("Verano {a}"),
            Periodo::Todos => "todos los períodos".into(),
        }
    }
}

/// Minúsculas y sin tildes, para comparar nombres.
pub fn plegar(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            otro => otro,
        })
        .collect()
}

/// Codifica un valor para ponerlo en la query string.
pub fn codificar(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Palabras para $search, sin comillas ni caracteres que rompan la consulta.
fn palabras(q: &str) -> Vec<String> {
    plegar(q)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn es_cuenta_de_sistema(nombre: &str) -> bool {
    let n = plegar(nombre);
    n.contains("reportes") || n.starts_with("teams ")
}

/// "CACERES MANUEL ADRIAN" -> "Caceres Manuel Adrian".
pub fn nombre_lindo(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(c) => c.to_uppercase().chain(cs.flat_map(char::to_lowercase)).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

const DIAS: [&str; 14] = [
    "lun", "mar", "mie", "jue", "vie", "sab", "dom", "lunes", "martes", "miercoles", "jueves", "viernes", "sabado",
    "domingo",
];

/// "MIE", "LUN_MAR_MIE_JUE", "Jueves"...
fn es_dia(p: &str) -> bool {
    let p = plegar(p);
    !p.is_empty() && p.split('_').all(|d| DIAS.contains(&d))
}

/// "LUN_MAR_MIE_JUE" -> "Lunes/Martes/Miércoles/Jueves".
pub fn dia_lindo(d: &str) -> String {
    if d.contains('_') {
        return d.split('_').map(dia_lindo).collect::<Vec<_>>().join("/");
    }
    match plegar(d).as_str() {
        "lun" => "Lunes".into(),
        "mar" => "Martes".into(),
        "mie" => "Miércoles".into(),
        "jue" => "Jueves".into(),
        "vie" => "Viernes".into(),
        "sab" => "Sábado".into(),
        "dom" => "Domingo".into(),
        _ => nombre_lindo(d),
    }
}

fn orden_turno(t: &str) -> u8 {
    match plegar(t).as_str() {
        "manana" => 0,
        "tarde" => 1,
        "noche" => 2,
        "online" => 3,
        _ => 4,
    }
}

fn orden_dia(d: &str) -> u8 {
    match plegar(d).as_str() {
        "lun" => 0,
        "mar" => 1,
        "mie" => 2,
        "jue" => 3,
        "vie" => 4,
        "sab" => 5,
        _ => 6,
    }
}

fn ordenar(secciones: &mut [(Seccion, Vec<String>)]) {
    // Período más reciente primero; dentro de cada uno, por turno, día y número.
    secciones.sort_by(|(a, _), (b, _)| {
        b.periodo
            .cmp(&a.periodo)
            .then(orden_turno(&a.turno).cmp(&orden_turno(&b.turno)))
            .then(orden_dia(&a.dia).cmp(&orden_dia(&b.dia)))
            .then(a.numero.cmp(&b.numero))
    });
}

/// Marca de una sección cuyos docentes Graph no devolvió.
pub const NO_LEIDO: &str = "\u{0}";

/// Texto que avisa que faltaron datos; las respuestas que lo tienen no se cachean.
pub const AVISO_INCOMPLETO: &str = "no pude leer los docentes, probá de nuevo en un rato";

/// Docentes (dueños) de cada sección, en el mismo orden.
async fn docentes(graph: &Graph, secciones: &[Seccion]) -> Resultado<Vec<Vec<String>>> {
    let rutas: Vec<String> = secciones.iter().map(|s| format!("/groups/{}/owners?$select=displayName", s.id)).collect();
    let cuerpos = graph.batch(&rutas).await?;
    Ok(cuerpos
        .into_iter()
        .map(|c| {
            let Some(lista) = c.and_then(|b| b["value"].as_array().cloned()) else {
                return vec![NO_LEIDO.to_string()];
            };
            let mut nombres: Vec<String> = lista
                .iter()
                .filter_map(|o| o["displayName"].as_str())
                .filter(|n| !es_cuenta_de_sistema(n))
                .map(nombre_lindo)
                .collect();
            nombres.sort();
            nombres
        })
        .collect())
}

/// Comisiones de una materia en el período, con sus docentes.
pub async fn por_materia(graph: &Graph, q: &str, periodo: &Periodo) -> Resultado<Vec<(Seccion, Vec<String>)>> {
    let mut secciones = secciones_de_materia(graph, q, periodo).await?;
    secciones.truncate(60);
    con_docentes(graph, secciones).await
}

/// Agrega los docentes a cada sección y ordena.
pub async fn con_docentes(graph: &Graph, secciones: Vec<Seccion>) -> Resultado<Vec<(Seccion, Vec<String>)>> {
    let profes = docentes(graph, &secciones).await?;
    let mut salida: Vec<(Seccion, Vec<String>)> = secciones.into_iter().zip(profes).collect();
    ordenar(&mut salida);
    Ok(salida)
}

/// Todas las comisiones (equipos) de una materia en el período, sin docentes.
pub async fn secciones_de_materia(graph: &Graph, q: &str, periodo: &Periodo) -> Resultado<Vec<Seccion>> {
    let ws = palabras(q);
    if ws.is_empty() {
        return Ok(Vec::new());
    }
    let search = format!("\"displayName:{}\"", ws.join(" "));
    let ruta = format!(
        "/groups?$search={}&$filter={}&$select=id,displayName,mailNickname&$top=100",
        codificar(&search),
        codificar("startswith(mailNickname,'Section_')")
    );
    let grupos = graph.get_todo(&ruta, true, 10).await?;
    let buscada = ws.join(" ");
    let mut secciones: Vec<Seccion> = grupos
        .iter()
        .filter_map(Seccion::desde_grupo)
        .filter(|s| periodo.incluye(&s.periodo))
        .filter(|s| palabras(&s.materia).join(" ").contains(&buscada))
        .collect();
    // Si hay coincidencia exacta ("programacion iii"), no mezclar con otras
    // que solo la contienen ("programacion ii" dentro de "programacion iii").
    if secciones.iter().any(|s| palabras(&s.materia).join(" ") == buscada) {
        secciones.retain(|s| palabras(&s.materia).join(" ") == buscada);
    }
    Ok(secciones)
}

pub struct Profesor {
    pub nombre: String,
    pub mail: String,
    pub secciones: Vec<Seccion>,
}

/// Docentes cuyo nombre coincide, con todas las comisiones que tienen a cargo.
pub async fn por_profesor(graph: &Graph, q: &str) -> Resultado<Vec<Profesor>> {
    let ws = palabras(q);
    if ws.is_empty() {
        return Ok(Vec::new());
    }
    let search = ws.iter().map(|w| format!("\"displayName:{w}\"")).collect::<Vec<_>>().join(" AND ");
    let ruta = format!("/users?$search={}&$select=id,displayName,mail&$top=100", codificar(&search));
    let mut usuarios = graph.get_todo(&ruta, true, 2).await?;
    usuarios.truncate(60);
    let rutas: Vec<String> = usuarios
        .iter()
        .map(|u| {
            format!(
                "/users/{}/ownedObjects/microsoft.graph.group?$select=id,displayName,mailNickname&$top=999",
                u["id"].as_str().unwrap_or_default()
            )
        })
        .collect();
    let propios = graph.batch(&rutas).await?;
    let mut salida: Vec<Profesor> = usuarios
        .iter()
        .zip(propios)
        .filter_map(|(u, p)| {
            let secciones: Vec<Seccion> = p?["value"].as_array()?.iter().filter_map(Seccion::desde_grupo).collect();
            if secciones.is_empty() {
                return None;
            }
            Some(Profesor {
                nombre: nombre_lindo(u["displayName"].as_str().unwrap_or_default()),
                mail: u["mail"].as_str().unwrap_or_default().to_string(),
                secciones,
            })
        })
        .collect();
    salida.sort_by(|a, b| a.nombre.cmp(&b.nombre));
    Ok(salida)
}

/// La comisión con ese número de equipo, con sus docentes.
pub async fn por_codigo(graph: &Graph, numero: &str) -> Resultado<Option<(Seccion, Vec<String>)>> {
    let numero: String = numero.chars().filter(char::is_ascii_digit).collect();
    if numero.is_empty() {
        return Ok(None);
    }
    let ruta = format!(
        "/groups?$filter={}&$select=id,displayName,mailNickname",
        codificar(&format!("mailNickname eq 'Section_{numero}'"))
    );
    let grupos = graph.get_todo(&ruta, false, 1).await?;
    let Some(seccion) = grupos.iter().find_map(Seccion::desde_grupo) else {
        return Ok(None);
    };
    let profes = docentes(graph, std::slice::from_ref(&seccion)).await?;
    Ok(Some((seccion, profes.into_iter().next().unwrap_or_default())))
}

// ---------- Texto para Discord ----------

const LIMITE: usize = 1900;

pub fn linea_seccion(s: &Seccion, profes: &[String], con_materia: bool) -> String {
    let profes = if profes.first().map(String::as_str) == Some(NO_LEIDO) {
        format!("_{AVISO_INCOMPLETO}_")
    } else if profes.is_empty() {
        "sin docente cargado".to_string()
    } else {
        profes.join(", ")
    };
    let cuando = [nombre_lindo(&s.turno), dia_lindo(&s.dia)]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if con_materia {
        format!("`{}` **{}** ({}, {}): {}", s.numero, s.materia, s.periodo, cuando, profes)
    } else {
        format!("`{}` {}: {}", s.numero, cuando, profes)
    }
}

/// Junta líneas sin pasarse del límite de Discord.
pub fn juntar(encabezado: String, lineas: Vec<String>) -> String {
    let mut out = encabezado;
    let total = lineas.len();
    for (i, l) in lineas.into_iter().enumerate() {
        if out.len() + l.len() + 1 > LIMITE {
            out.push_str(&format!("\n… y {} más. Afiná la búsqueda o el período.", total - i));
            break;
        }
        out.push('\n');
        out.push_str(&l);
    }
    out
}

pub fn texto_materia(q: &str, periodo: &Periodo, res: &[(Seccion, Vec<String>)]) -> String {
    if res.is_empty() {
        return format!(
            "No encontré comisiones de **{q}** en {}. Probá con otro período (por ejemplo `todos`) o con otro nombre.",
            periodo.etiqueta()
        );
    }
    let mut materias: Vec<&str> = res.iter().map(|(s, _)| s.materia.as_str()).collect();
    materias.dedup();
    let varias_materias = materias.len() > 1;
    let mut lineas = Vec::new();
    let mut periodo_actual = String::new();
    for (s, p) in res {
        if s.periodo != periodo_actual {
            periodo_actual = s.periodo.clone();
            lineas.push(format!("__{}__", if periodo_actual.is_empty() { "sin período" } else { &periodo_actual }));
        }
        lineas.push(linea_seccion(s, p, varias_materias));
    }
    let titulo = if varias_materias { q.to_string() } else { res[0].0.materia.clone() };
    juntar(format!("**{titulo}** en {}: {} comisiones", periodo.etiqueta(), res.len()), lineas)
}

pub fn texto_profesor(q: &str, periodo: &Periodo, res: &[Profesor]) -> String {
    if res.is_empty() {
        return format!("No encontré docentes que coincidan con **{q}** y tengan comisiones en Teams.");
    }
    let mut bloques = Vec::new();
    for p in res {
        let mut del_periodo: Vec<(Seccion, Vec<String>)> =
            p.secciones.iter().filter(|s| periodo.incluye(&s.periodo)).map(|s| (s.clone(), Vec::new())).collect();
        ordenar(&mut del_periodo);
        let mail = if p.mail.is_empty() { String::new() } else { format!(" ({})", p.mail) };
        bloques.push(format!("**{}**{}", p.nombre, mail));
        if del_periodo.is_empty() {
            let mut otros: Vec<&str> = p.secciones.iter().map(|s| s.periodo.as_str()).filter(|x| !x.is_empty()).collect();
            otros.sort();
            otros.dedup();
            bloques.push(format!("Sin comisiones en {}. Tiene en: {}", periodo.etiqueta(), otros.join(", ")));
        }
        for (s, _) in del_periodo {
            let cuando = [nombre_lindo(&s.turno), dia_lindo(&s.dia)]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let per = if matches!(periodo, Periodo::Todos) { format!("{}, ", s.periodo) } else { String::new() };
            bloques.push(format!("`{}` {} ({}{})", s.numero, s.materia, per, cuando));
        }
    }
    juntar(format!("Docentes que coinciden con **{q}**, comisiones de {}:", periodo.etiqueta()), bloques)
}

pub fn texto_codigo(numero: &str, res: Option<&(Seccion, Vec<String>)>) -> String {
    match res {
        None => format!("No encontré el equipo de la comisión `{numero}` en Teams."),
        Some((s, p)) => format!("{}", linea_seccion(s, p, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fecha(a: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(a, m, d).unwrap()
    }

    #[test]
    fn periodo_por_fecha() {
        assert_eq!(Periodo::para_fecha(fecha(2026, 11, 26)), Periodo::Cuatrimestre(2026, 2));
        assert_eq!(Periodo::para_fecha(fecha(2026, 4, 1)), Periodo::Cuatrimestre(2026, 1));
        assert_eq!(Periodo::para_fecha(fecha(2027, 1, 20)), Periodo::Verano(2027));
    }

    #[test]
    fn periodo_escrito() {
        let hoy = fecha(2026, 11, 26);
        assert_eq!(Periodo::parsear("", hoy), Some(Periodo::Cuatrimestre(2026, 2)));
        assert_eq!(Periodo::parsear("2026-1C", hoy), Some(Periodo::Cuatrimestre(2026, 1)));
        assert_eq!(Periodo::parsear("1c", hoy), Some(Periodo::Cuatrimestre(2026, 1)));
        assert_eq!(Periodo::parsear("verano", hoy), Some(Periodo::Verano(2027)));
        assert_eq!(Periodo::parsear("Verano 2026", hoy), Some(Periodo::Verano(2026)));
        assert_eq!(Periodo::parsear("todos", hoy), Some(Periodo::Todos));
        assert_eq!(Periodo::parsear("cualquiera", hoy), None);
    }

    #[test]
    fn incluye_periodo() {
        assert!(Periodo::Cuatrimestre(2026, 2).incluye("2026-2C"));
        assert!(!Periodo::Cuatrimestre(2026, 2).incluye("2026-1C"));
        assert!(Periodo::Cuatrimestre(2026, 2).incluye("2026-ANUAL"));
        assert!(Periodo::Verano(2027).incluye("2027-VERANO"));
        assert!(!Periodo::Verano(2027).incluye("2027-1C"));
        assert!(!Periodo::Verano(2026).incluye("2026-ANUAL"));
    }

    #[test]
    fn parsea_nombre_de_equipo() {
        let s = Seccion::desde_nombre("x", "583158", "Jueves 583158 - 2026-2C - TARDE - JUE - FISICA GENERAL");
        assert_eq!(s.periodo, "2026-2C");
        assert_eq!(s.turno, "TARDE");
        assert_eq!(s.dia, "JUE");
        assert_eq!(s.materia, "FISICA GENERAL");
        let s = Seccion::desde_nombre("x", "592786", "592786 - 2027- - SIN AULA - ONLINE - VIE - SIA-FACE/FARU");
        assert_eq!((s.periodo.as_str(), s.turno.as_str(), s.dia.as_str()), ("2027", "ONLINE", "VIE"));
        assert_eq!(s.materia, "SIA-FACE/FARU");
        let s = Seccion::desde_nombre("x", "551100", "551100 - 2026-VERANO - ONLINE - LUN_MAR_MIE_JUE - INTRODUCCION A PYTHON");
        assert_eq!((s.periodo.as_str(), s.dia.as_str()), ("2026-VERANO", "LUN_MAR_MIE_JUE"));
        assert_eq!(dia_lindo(&s.dia), "Lunes/Martes/Miércoles/Jueves");
        let s = Seccion::desde_nombre("x", "1", "1 - 2026-2C - NOCHE - MAR - MARKETING");
        assert_eq!((s.dia.as_str(), s.materia.as_str()), ("MAR", "MARKETING"));
        let g = serde_json::json!({"id": "1", "displayName": "Algo", "mailNickname": "otro"});
        assert!(Seccion::desde_grupo(&g).is_none());
    }

    #[test]
    fn textos() {
        assert_eq!(plegar("CÁCERES Ñandú"), "caceres nandu");
        assert_eq!(nombre_lindo("CACERES MANUEL ADRIAN"), "Caceres Manuel Adrian");
        assert!(es_cuenta_de_sistema("Reportes UADE"));
        assert!(es_cuenta_de_sistema("Teams Encuentros"));
        assert!(!es_cuenta_de_sistema("Godio Claudio Jose"));
        assert_eq!(codificar("a b'"), "a%20b%27");
    }
}
