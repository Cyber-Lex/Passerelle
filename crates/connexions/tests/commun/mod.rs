use connexions::{End, Question, Screen, Services};
use std::sync::{Arc, Mutex};

/// Écran sans interface : répond aux questions par la première réponse dont la clé figure dans le texte.
#[derive(Default)]
pub struct Robot {
    pub text: Mutex<Vec<u8>>,
    pub asked: Mutex<Vec<String>>,
    pub end: Mutex<Option<End>>,
    pub services: Mutex<Option<Services>>,
    answers: Vec<(&'static str, String)>,
}

impl Robot {
    pub fn new(answers: &[(&'static str, &str)]) -> Arc<Self> {
        Arc::new(Self {
            answers: answers.iter().map(|a| (a.0, a.1.to_string())).collect(),
            ..Default::default()
        })
    }
}

impl Screen for Robot {
    fn output(&self, data: &[u8]) {
        self.text.lock().unwrap().extend(data);
    }
    fn connected(&self, services: Services) {
        *self.services.lock().unwrap() = Some(services);
    }
    fn ask(&self, q: Question) {
        let about = format!("{} | {}", q.title, q.detail);
        let found = self.answers.iter().find(|a| about.contains(a.0));
        self.asked.lock().unwrap().push(about.clone());
        let _ = q
            .reply
            .send(found.map(|a| q.fields.iter().map(|_| a.1.clone()).collect()));
    }
    fn ended(&self, end: End) {
        *self.end.lock().unwrap() = Some(end);
    }
}
