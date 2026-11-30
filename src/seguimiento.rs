//! Seguimiento diario de materias: una vez por día, a la misma hora en que se
//! pidió, avisa si UADE creó equipos de Teams nuevos de esa materia.
//!
//! Se guarda en `DATA_DIR/seguimientos.json`. Para cada seguimiento se
//! recuerdan los números de equipo ya vistos (solo se agregan, nunca se
//! quitan): así un equipo que la búsqueda de Graph no devuelve un día no se
//! anuncia dos veces como nuevo.

use crate::graph::{Graph, Resultado};
use crate::uade::{self, Periodo, Seccion};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use tokio::sync::Mutex;

pub const DIA: i64 = 24 * 60 * 60;
pub const MAX_POR_USUARIO: usize = 10;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Seguimiento {
    pub usuario: u64,
    pub canal: u64,
    /// Lo que escribió el usuario.
    pub materia: String,
    /// Próxima revisión, en segundos Unix.
    pub proximo: i64,
    /// Números de equipo ya vistos.
    pub vistos: BTreeSet<String>,
}

pub struct Seguimientos {
    ruta: PathBuf,
    lista: Mutex<Vec<Seguimiento>>,
}

impl Seguimientos {
    pub fn cargar(dir: &std::path::Path) -> Seguimientos {
        let ruta = dir.join("seguimientos.json");
        let lista = std::fs::read(&ruta)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Seguimientos { ruta, lista: Mutex::new(lista) }
    }

    fn escribir(&self, lista: &[Seguimiento]) {
        let tmp = self.ruta.with_extension("json.tmp");
        let datos = serde_json::to_vec_pretty(lista).unwrap_or_default();
        if let Err(e) = std::fs::write(&tmp, datos).and_then(|_| std::fs::rename(&tmp, &self.ruta)) {
            eprintln!("no pude guardar los seguimientos: {e}");
        }
    }

    /// Agrega o reemplaza el seguimiento de esa materia para ese usuario.
    /// Devuelve Err con el mensaje si el usuario ya tiene el máximo.
    pub async fn agregar(&self, nuevo: Seguimiento) -> Result<(), String> {
        let mut lista = self.lista.lock().await;
        let clave = uade::plegar(&nuevo.materia);
        if let Some(existente) = lista.iter_mut().find(|s| s.usuario == nuevo.usuario && uade::plegar(&s.materia) == clave) {
            *existente = nuevo;
        } else {
            if lista.iter().filter(|s| s.usuario == nuevo.usuario).count() >= MAX_POR_USUARIO {
                return Err(format!("Ya seguís {MAX_POR_USUARIO} materias. Dejá de seguir alguna con /dejar-de-seguir."));
            }
            lista.push(nuevo);
        }
        self.escribir(&lista);
        Ok(())
    }

    pub async fn quitar(&self, usuario: u64, materia: &str) -> bool {
        let mut lista = self.lista.lock().await;
        let clave = uade::plegar(materia.trim());
        let antes = lista.len();
        lista.retain(|s| !(s.usuario == usuario && uade::plegar(&s.materia) == clave));
        let cambio = lista.len() != antes;
        if cambio {
            self.escribir(&lista);
        }
        cambio
    }

    pub async fn de_usuario(&self, usuario: u64) -> Vec<Seguimiento> {
        self.lista.lock().await.iter().filter(|s| s.usuario == usuario).cloned().collect()
    }

    /// Los que ya tienen que revisarse.
    pub async fn vencidos(&self, ahora: i64) -> Vec<Seguimiento> {
        self.lista.lock().await.iter().filter(|s| s.proximo <= ahora).cloned().collect()
    }

    /// Guarda el resultado de una revisión: suma los vistos y fija la próxima.
    pub async fn actualizar(&self, viejo: &Seguimiento, vistos: &BTreeSet<String>, proximo: i64) {
        let mut lista = self.lista.lock().await;
        if let Some(s) = lista.iter_mut().find(|s| s.usuario == viejo.usuario && s.materia == viejo.materia) {
            s.vistos.extend(vistos.iter().cloned());
            s.proximo = proximo;
            self.escribir(&lista);
        }
    }
}

/// La próxima revisión a la misma hora del día, siempre en el futuro.
pub fn siguiente(proximo: i64, ahora: i64) -> i64 {
    if proximo > ahora {
        return proximo;
    }
    proximo + ((ahora - proximo) / DIA + 1) * DIA
}

/// Todos los equipos de la materia, de cualquier período.
pub async fn equipos(graph: &Graph, materia: &str) -> Resultado<Vec<Seccion>> {
    uade::secciones_de_materia(graph, materia, &Periodo::Todos).await
}

pub fn numeros(secciones: &[Seccion]) -> BTreeSet<String> {
    secciones.iter().map(|s| s.numero.clone()).collect()
}

/// Resumen de los equipos que ya existen, por período.
pub fn resumen_periodos(secciones: &[Seccion]) -> String {
    let mut por_periodo: std::collections::BTreeMap<&str, usize> = Default::default();
    for s in secciones {
        *por_periodo.entry(if s.periodo.is_empty() { "sin período" } else { s.periodo.as_str() }).or_default() += 1;
    }
    por_periodo.iter().rev().map(|(p, n)| format!("{p}: {n}")).collect::<Vec<_>>().join(", ")
}

/// Mensaje diario. `nuevos` ya viene con docentes.
pub fn texto_revision(usuario: u64, materia: &str, nuevos: &[(Seccion, Vec<String>)], total: usize) -> String {
    if nuevos.is_empty() {
        return format!("<@{usuario}> **{materia}**: hoy no aparecieron equipos nuevos en Teams ({total} en total).");
    }
    let lineas = nuevos.iter().map(|(s, p)| uade::linea_seccion(s, p, true)).collect();
    uade::juntar(
        format!(
            "<@{usuario}> **{materia}**: aparecieron {} equipos nuevos en Teams ({total} en total):",
            nuevos.len()
        ),
        lineas,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misma_hora_del_dia() {
        let base = 1_000_000;
        assert_eq!(siguiente(base + 50, base), base + 50);
        assert_eq!(siguiente(base, base), base + DIA);
        // Si el bot estuvo apagado tres días, sigue a la misma hora.
        assert_eq!(siguiente(base, base + 3 * DIA + 10), base + 4 * DIA);
    }

    #[test]
    fn mensaje_sin_novedades() {
        let t = texto_revision(7, "Programacion III", &[], 17);
        assert!(t.contains("<@7>") && t.contains("no aparecieron") && t.contains("17"));
    }

    #[test]
    fn mensaje_con_novedades() {
        let s = Seccion::desde_nombre("x", "610001", "610001 - 2027-VERANO - NOCHE - LUN_MAR_MIE_JUE - PROGRAMACION III");
        let t = texto_revision(7, "Programacion III", &[(s, vec!["Caceres Manuel Adrian".into()])], 18);
        assert!(t.contains("1 equipos nuevos") && t.contains("610001") && t.contains("Caceres Manuel Adrian"));
    }

    #[tokio::test]
    async fn guarda_y_respeta_el_maximo() {
        let dir = std::env::temp_dir().join(format!("seguimientos-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("seguimientos.json"));
        let segs = Seguimientos::cargar(&dir);
        for i in 0..MAX_POR_USUARIO {
            let s = Seguimiento { usuario: 1, canal: 2, materia: format!("Materia {i}"), proximo: 0, vistos: BTreeSet::new() };
            segs.agregar(s).await.unwrap();
        }
        let extra = Seguimiento { usuario: 1, canal: 2, materia: "Otra".into(), proximo: 0, vistos: BTreeSet::new() };
        assert!(segs.agregar(extra).await.is_err());
        // La misma materia con otra escritura reemplaza en vez de sumar.
        let mismo = Seguimiento { usuario: 1, canal: 3, materia: "MATERIA 0".into(), proximo: 5, vistos: BTreeSet::new() };
        segs.agregar(mismo).await.unwrap();
        assert_eq!(segs.de_usuario(1).await.len(), MAX_POR_USUARIO);
        let recargado = Seguimientos::cargar(&dir);
        assert_eq!(recargado.de_usuario(1).await.len(), MAX_POR_USUARIO);
        assert!(recargado.quitar(1, "materia 0").await);
        assert_eq!(recargado.vencidos(4).await.len(), MAX_POR_USUARIO - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
