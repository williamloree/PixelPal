//! Limites d'usage de l'abonnement Claude (Pro, Max) : ce qu'il te reste sur 5 h et sur la semaine.
//!
//! Il n'existe pas d'API publique pour ces limites. Claude Code les donne en revanche à sa ligne d'état
//! (`rate_limits.five_hour` / `seven_day` : `used_percentage` et `resets_at`, en secondes Unix).
//! `pixelpal.exe --statusline` sert donc de ligne d'état à Claude Code : il recopie ces limites dans
//! `%APPDATA%\PixelPal\claude-quota.json`, que PixelPal relit. Elles se mettent à jour à chaque réponse de Claude Code.

use serde_json::{Value, json};
use std::path::PathBuf;

/// Une fenêtre de limite : pourcentage déjà utilisé et instant (secondes Unix) où elle repart à zéro.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fenetre { pub utilise: f32, pub reset: u64 }

impl Fenetre {
    /// Pourcentage restant à l'instant `now` ; une fois le reset passé, tout est de nouveau disponible.
    pub fn reste(&self, now: u64) -> f32 {
        if self.reset > 0 && now >= self.reset { 100.0 } else { (100.0 - self.utilise).clamp(0.0, 100.0) }
    }
    /// Secondes avant la remise à zéro (None si inconnue ou déjà passée).
    pub fn dans(&self, now: u64) -> Option<u64> { if self.reset > now { Some(self.reset - now) } else { None } }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quota {
    pub cinq_h: Option<Fenetre>,
    pub semaine: Option<Fenetre>,
    pub recu: u64, // quand Claude Code les a données (secondes Unix)
}

impl Quota {
    /// Le plus petit pourcentage restant (ce qui bloquera en premier).
    pub fn mini(&self, now: u64) -> f32 {
        [self.cinq_h, self.semaine].iter().flatten().map(|f| f.reste(now)).fold(100.0, f32::min)
    }
}

pub fn maintenant() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Fichier partagé par tous les profils : il n'y a qu'un compte Claude par session Windows.
pub fn fichier() -> PathBuf { crate::config::dossier(&None).join("claude-quota.json") }

fn fenetre(v: &Value) -> Option<Fenetre> {
    let utilise = v["used_percentage"].as_f64()? as f32;
    let reset = v["resets_at"].as_u64().or_else(|| v["resets_at"].as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0);
    Some(Fenetre { utilise, reset })
}

/// Limites contenues dans l'entrée JSON de la ligne d'état (None si Claude Code n'en donne pas encore).
pub fn depuis_ligne_etat(entree: &Value, now: u64) -> Option<Quota> {
    let r = &entree["rate_limits"];
    let q = Quota { cinq_h: fenetre(&r["five_hour"]), semaine: fenetre(&r["seven_day"]), recu: now };
    if q.cinq_h.is_none() && q.semaine.is_none() { None } else { Some(q) }
}

/// Dernières limites connues.
pub fn lire() -> Option<Quota> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(fichier()).ok()?).ok()?;
    let mut q = depuis_ligne_etat(&v, 0)?;
    q.recu = v["recu"].as_u64().unwrap_or(0);
    Some(q)
}

fn enregistrer(rate_limits: &Value, now: u64) {
    let f = fichier();
    if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
    // écriture puis renommage : PixelPal ne lit jamais un fichier à moitié écrit
    let tmp = f.with_extension("json.tmp");
    if std::fs::write(&tmp, json!({"rate_limits": rate_limits, "recu": now}).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &f);
    }
}

/// Durée lisible : « 45 min », « 2 h 10 », « 3 j 4 h ».
pub fn duree(secs: u64) -> String {
    let m = secs / 60;
    if m < 60 { format!("{} min", m.max(1)) }
    else if m < 24 * 60 { let (h, mm) = (m / 60, m % 60); if mm == 0 { format!("{h} h") } else { format!("{h} h {mm:02}") } }
    else { let (j, h) = (m / 1440, (m % 1440) / 60); if h == 0 { format!("{j} j") } else { format!("{j} j {h} h") } }
}

/// Ce qu'il dit en lisant son panneau, et l'animation qui va avec son humeur.
pub fn annonce(q: Option<&Quota>, now: u64) -> (String, &'static str) {
    let Some(q) = q else {
        return ("Pas de nouvelles de Claude… Branche-moi à Claude Code (panneau > Soins > Claude).".into(), "idle");
    };
    let partie = |f: &Fenetre, nom: &str| match f.dans(now) {
        Some(s) => format!("{:.0} % sur {nom} (recharge dans {})", f.reste(now), duree(s)),
        None => format!("100 % sur {nom} (tout neuf !)"),
    };
    let parties: Vec<String> = [(q.cinq_h, "5 h"), (q.semaine, "la semaine")].iter()
        .filter_map(|&(f, nom)| f.as_ref().map(|f| partie(f, nom))).collect();
    let mut texte = format!("Claude : il te reste {}.", parties.join(", et "));
    let mini = q.mini(now);
    let (avis, anim) = if mini < 10.0 { ("Presque à sec ! Garde tes questions pour plus tard…", "faible") }
        else if mini < 25.0 { ("Ça baisse… vas-y doucement.", "idle") }
        else if mini > 75.0 { ("On a de la marge, fonce !", "happy") }
        else { ("Ça va, on tient le rythme.", "idle") };
    texte.push(' ');
    texte.push_str(avis);
    if q.recu > 0 && now > q.recu + 3 * 3600 { texte.push_str(&format!(" (nouvelles d'il y a {})", duree(now - q.recu))); }
    (texte, anim)
}

/// Mode `--statusline` : lancé par Claude Code, qui donne son état en JSON sur l'entrée standard.
/// On garde les limites, puis on affiche une ligne courte (sauf avec `--muet`, pour l'ajouter à une ligne d'état existante).
pub fn ligne_etat(muet: bool) {
    use std::io::{Read, Write};
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    let entree: Value = serde_json::from_str(&s).unwrap_or(Value::Null);
    let now = maintenant();
    let q = depuis_ligne_etat(&entree, now);
    if q.is_some() { enregistrer(&entree["rate_limits"], now); }
    if muet { return; }
    let mut morceaux = vec![];
    if let Some(m) = entree["model"]["display_name"].as_str() { morceaux.push(m.to_string()); }
    if let Some(q) = &q {
        for (f, nom) in [(q.cinq_h, "5 h"), (q.semaine, "semaine")] {
            if let Some(f) = f { morceaux.push(format!("{nom} : {:.0} % restants", f.reste(now))); }
        }
    }
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{}", morceaux.join(" · "));
    let _ = out.flush();
}

// ---------- branchement à Claude Code (settings.json) ----------

/// Fichier de réglages de Claude Code : `%USERPROFILE%\.claude\settings.json` (ou `CLAUDE_CONFIG_DIR`).
pub fn reglages() -> PathBuf {
    let dossier = std::env::var("CLAUDE_CONFIG_DIR").ok().filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
        std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(".")).join(".claude")
    });
    dossier.join("settings.json")
}

/// Commande de ligne d'état pour cet exécutable. Barres obliques et `~` : Claude Code la lance
/// avec Git Bash s'il est installé (qui mange les `\`), sinon avec PowerShell.
pub fn commande() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("exécutable introuvable ({e})"))?;
    let mut p = exe.to_string_lossy().replace('\\', "/");
    if let Ok(home) = std::env::var("USERPROFILE") {
        let h = home.replace('\\', "/");
        let debut = p.get(..h.len()).is_some_and(|d| !h.is_empty() && d.eq_ignore_ascii_case(&h));
        if let Some(reste) = p.get(h.len()..).filter(|r| debut && r.starts_with('/')) { p = format!("~{reste}"); }
    }
    Ok(if !p.contains(' ') { format!("{p} --statusline") }
        else if let Some(reste) = p.strip_prefix("~/") { format!("~/\"{reste}\" --statusline") }
        else { format!("\"{p}\" --statusline") })
}

#[derive(Clone)]
pub enum Branchement { Absent, Branche, Autre(String) }

fn est_pixelpal(c: &str) -> bool { c.to_lowercase().contains("pixelpal") && c.contains("--statusline") }

/// La ligne d'état de Claude Code est-elle déjà la nôtre ?
pub fn branchement() -> Branchement {
    let v: Value = std::fs::read_to_string(reglages()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    match &v["statusLine"] {
        Value::Null => Branchement::Absent,
        s => match s["command"].as_str() {
            Some(c) if est_pixelpal(c) => Branchement::Branche,
            Some(c) => Branchement::Autre(c.to_string()),
            None => Branchement::Autre(s.to_string()),
        },
    }
}

fn lire_reglages() -> Result<Value, String> {
    let brut = std::fs::read_to_string(reglages()).unwrap_or_default();
    if brut.trim().is_empty() { return Ok(json!({})); }
    let v: Value = serde_json::from_str(&brut).map_err(|e| format!("settings.json de Claude Code illisible ({e}) : je n'y touche pas."))?;
    if v.is_object() { Ok(v) } else { Err("settings.json de Claude Code inattendu : je n'y touche pas.".into()) }
}

fn ecrire_reglages(v: &Value) -> Result<(), String> {
    let f = reglages();
    if let Some(d) = f.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    // sauvegarde de l'original, une seule fois
    let copie = f.with_extension("json.avant-pixelpal");
    if f.exists() && !copie.exists() { let _ = std::fs::copy(&f, &copie); }
    let texte = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&f, texte + "\n").map_err(|e| format!("écriture de {} impossible ({e})", f.display()))
}

/// Installe `pixelpal.exe --statusline` comme ligne d'état de Claude Code (jamais par-dessus une autre).
pub fn brancher() -> Result<String, String> {
    let cmd = commande()?;
    match branchement() {
        Branchement::Branche => return Ok("Déjà branché à Claude Code.".into()),
        Branchement::Autre(_) => return Err(format!("Tu as déjà une ligne d'état dans Claude Code. Ajoute-lui cet appel (même entrée JSON) : {cmd} --muet")),
        Branchement::Absent => {}
    }
    let mut v = lire_reglages()?;
    v["statusLine"] = json!({"type": "command", "command": cmd, "padding": 0});
    ecrire_reglages(&v)?;
    Ok("Branché ! Il saura ce qu'il te reste dès ta prochaine question à Claude Code.".into())
}

/// Retire notre ligne d'état de Claude Code (seulement si c'est la nôtre).
pub fn debrancher() -> Result<String, String> {
    if !matches!(branchement(), Branchement::Branche) { return Err("La ligne d'état de Claude Code n'est pas celle de PixelPal.".into()); }
    let mut v = lire_reglages()?;
    if let Some(o) = v.as_object_mut() { o.remove("statusLine"); }
    ecrire_reglages(&v)?;
    Ok("Débranché de Claude Code.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_les_limites_de_la_ligne_d_etat() {
        let e = json!({"model": {"display_name": "Opus"}, "rate_limits": {
            "five_hour": {"used_percentage": 23.5, "resets_at": 1738425600u64},
            "seven_day": {"used_percentage": 41.2, "resets_at": 1738857600u64}}});
        let q = depuis_ligne_etat(&e, 1738420000).unwrap();
        assert_eq!(q.cinq_h, Some(Fenetre { utilise: 23.5, reset: 1738425600 }));
        assert!((q.semaine.unwrap().reste(1738420000) - 58.8).abs() < 0.01);
        assert!((q.mini(1738420000) - 58.8).abs() < 0.01);
        // une fois la fenêtre de 5 h passée, tout est de nouveau disponible
        assert_eq!(q.cinq_h.unwrap().reste(1738425600), 100.0);
    }

    #[test]
    fn sans_limites_rien() {
        assert!(depuis_ligne_etat(&json!({"model": {}}), 1).is_none());
        assert!(depuis_ligne_etat(&Value::Null, 1).is_none());
        // une seule fenêtre suffit
        let q = depuis_ligne_etat(&json!({"rate_limits": {"seven_day": {"used_percentage": 90}}}), 1).unwrap();
        assert!(q.cinq_h.is_none() && q.semaine.is_some());
    }

    #[test]
    fn durees_lisibles() {
        assert_eq!(duree(20), "1 min");
        assert_eq!(duree(45 * 60), "45 min");
        assert_eq!(duree(2 * 3600 + 10 * 60), "2 h 10");
        assert_eq!(duree(3 * 3600), "3 h");
        assert_eq!(duree(3 * 86400 + 4 * 3600), "3 j 4 h");
    }

    #[test]
    fn annonce_selon_le_niveau() {
        let now = 1_000_000;
        let q = |u5: f32, u7: f32| Quota { cinq_h: Some(Fenetre { utilise: u5, reset: now + 7800 }),
            semaine: Some(Fenetre { utilise: u7, reset: now + 3 * 86400 }), recu: now };
        let (t, a) = annonce(Some(&q(23.0, 41.0)), now);
        assert!(t.contains("77 % sur 5 h (recharge dans 2 h 10)") && t.contains("59 % sur la semaine"), "{t}");
        assert_eq!(a, "idle");
        assert_eq!(annonce(Some(&q(95.0, 50.0)), now).1, "faible");
        assert_eq!(annonce(Some(&q(5.0, 10.0)), now).1, "happy");
        assert!(annonce(None, now).0.contains("Claude Code"));
    }
}
