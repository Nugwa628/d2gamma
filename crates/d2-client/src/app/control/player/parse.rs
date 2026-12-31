//! The words of the player commands.

use d2_proto::dev::DevCommand;

use super::{Item, Kind, Unit};
use crate::world_view::script_skills::name_key;

/// One command with its own time limit, if the line gives one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub cmd: Cmd,
    /// `max SECONDS`.
    pub max: Option<u32>,
}

/// Which unit or item a command means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub kind: Option<Kind>,
    pub what: What,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Any,
    /// A name, as [`name_key`] folds it.
    Name(String),
    Class(u32),
    Guid(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    GotoLevel(String),
    GotoPoint(i32, i32),
    GotoUnit(Spec),
    Talk(Spec),
    Choose(String),
    Leave,
    Attack {
        target: Spec,
        skill: Option<String>,
    },
    Clear {
        radius: u32,
        skill: Option<String>,
    },
    Cast {
        skill: String,
        at: Option<Spec>,
    },
    Pickup(Spec),
    Equip {
        item: Spec,
        slot: Option<u8>,
    },
    Use(Spec),
    Buy {
        item: Spec,
        count: u32,
    },
    Sell(Spec),
    Waypoint(String),
    Operate(Spec),
    Learn {
        skill: String,
        count: u32,
    },
    Spend {
        stat: u8,
        count: u32,
    },
    Wait(u32),
    WaitUntil(String),
    Look,
    Put {
        item: Spec,
        into: Into,
    },
    Press(String),
    /// Takes the items back from the character's own body.
    Corpse,
    Unequip(Off),
    Drop(Spec),
    /// Puts a skill on the left (0) or right (1) mouse button.
    Assign {
        skill: String,
        hand: usize,
    },
    Help(DevCommand),
}

/// What `unequip` takes off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Off {
    Slot(u8),
    Item(Spec),
}

/// Where `put` puts an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Into {
    /// The open window that takes items.
    Window,
    Inventory,
    /// An item with sockets.
    Item(Spec),
}

impl Cmd {
    pub fn name(&self) -> &'static str {
        match self {
            Cmd::GotoLevel(_) | Cmd::GotoPoint(..) | Cmd::GotoUnit(_) => "goto",
            Cmd::Talk(_) => "talk",
            Cmd::Choose(_) => "choose",
            Cmd::Leave => "leave",
            Cmd::Attack { .. } => "attack",
            Cmd::Clear { .. } => "clear",
            Cmd::Cast { .. } => "cast",
            Cmd::Pickup(_) => "pickup",
            Cmd::Equip { .. } => "equip",
            Cmd::Use(_) => "use",
            Cmd::Buy { .. } => "buy",
            Cmd::Sell(_) => "sell",
            Cmd::Waypoint(_) => "waypoint",
            Cmd::Operate(_) => "operate",
            Cmd::Learn { .. } => "learn",
            Cmd::Spend { .. } => "spend",
            Cmd::Wait(_) | Cmd::WaitUntil(_) => "wait",
            Cmd::Look => "look",
            Cmd::Put { .. } => "put",
            Cmd::Press(_) => "press",
            Cmd::Corpse => "corpse",
            Cmd::Unequip(_) => "unequip",
            Cmd::Drop(_) => "drop",
            Cmd::Assign { .. } => "assign",
            Cmd::Help(_) => "dev",
        }
    }

    /// The time limit in seconds when the line gives none.
    pub fn limit(&self) -> u32 {
        match self {
            Cmd::GotoLevel(_) => 600,
            Cmd::GotoPoint(..) | Cmd::GotoUnit(_) | Cmd::Waypoint(_) | Cmd::Operate(_) => 300,
            Cmd::Attack { .. } | Cmd::Clear { .. } | Cmd::Talk(_) | Cmd::Corpse => 180,
            Cmd::Pickup(_) | Cmd::Cast { .. } => 60,
            Cmd::Wait(s) => s.saturating_add(1),
            Cmd::WaitUntil(_) | Cmd::Choose(_) | Cmd::Put { .. } => 60,
            _ => 30,
        }
    }
}

/// The words that start a player command.
pub const WORDS: [&str; 25] = [
    "goto", "talk", "choose", "leave", "attack", "clear", "cast", "pickup", "equip", "use", "buy",
    "sell", "waypoint", "operate", "learn", "spend", "wait", "look", "dev", "drink", "put",
    "corpse", "unequip", "drop", "assign",
];

/// The body locations by name.
const SLOTS: [(&str, u8); 10] = [
    ("head", 1),
    ("neck", 2),
    ("torso", 3),
    ("right_arm", 4),
    ("left_arm", 5),
    ("right_ring", 6),
    ("left_ring", 7),
    ("waist", 8),
    ("feet", 9),
    ("hands", 10),
];

fn slot(name: &str) -> Option<u8> {
    let named = |s: &&(&str, u8)| s.0.eq_ignore_ascii_case(name);
    SLOTS.iter().find(named).map(|s| s.1)
}

impl Spec {
    pub fn parse(text: &str) -> Result<Spec, String> {
        let text = text.trim();
        let (kind, rest) = match text.split_once(':') {
            None => (None, text),
            Some((k, rest)) => {
                let kind = match k.to_ascii_lowercase().as_str() {
                    "npc" => Kind::Npc,
                    "monster" => Kind::Monster,
                    "object" => Kind::Object,
                    "item" => Kind::Item,
                    "exit" => Kind::Exit,
                    _ => return Err(format!("`{k}:`: npc, monster, object, item or exit")),
                };
                (Some(kind), rest)
            }
        };
        let what = if rest.is_empty() {
            return Err("name a target, `KIND:CLASS`, `#GUID` or `*`".into());
        } else if rest == "*" {
            What::Any
        } else if let Some(g) = rest.strip_prefix('#') {
            What::Guid(g.parse().map_err(|_| format!("`{rest}`: not a GUID"))?)
        } else if let (Some(_), Ok(n)) = (kind, rest.parse()) {
            What::Class(n)
        } else {
            What::Name(name_key(rest))
        };
        Ok(Spec {
            kind,
            what,
            text: text.to_owned(),
        })
    }

    pub fn takes(&self, u: &Unit) -> bool {
        self.kind.is_none_or(|k| k == u.kind)
            && u.kind != Kind::Player
            && match &self.what {
                What::Any => true,
                What::Name(n) => name_key(&u.name) == *n,
                What::Class(c) => u.class == *c,
                What::Guid(g) => u.key.guid == *g,
            }
    }

    pub fn takes_item(&self, i: &Item) -> bool {
        self.kind.is_none_or(|k| k == Kind::Item)
            && match &self.what {
                What::Any => true,
                What::Name(n) => {
                    name_key(&i.code) == *n || i.name.lines().any(|l| name_key(l) == *n)
                }
                What::Class(_) => false,
                What::Guid(g) => i.guid == *g,
            }
    }
}

/// `words` cut at the last `word`: what is before it and after it.
fn cut<'a>(words: &'a [&'a str], word: &str) -> (&'a [&'a str], Option<&'a [&'a str]>) {
    match words.iter().rposition(|w| w.eq_ignore_ascii_case(word)) {
        Some(i) if i > 0 => (&words[..i], Some(&words[i + 1..])),
        _ => (words, None),
    }
}

/// `words` without a last number, and that number.
fn count<'a>(words: &'a [&'a str]) -> (&'a [&'a str], u32) {
    match words.split_last() {
        Some((n, rest)) if !rest.is_empty() => match n.parse() {
            Ok(n) => (rest, n),
            Err(_) => (words, 1),
        },
        _ => (words, 1),
    }
}

fn text(words: &[&str], what: &str) -> Result<String, String> {
    if words.is_empty() {
        return Err(format!("{what} is missing"));
    }
    Ok(words.join(" "))
}

/// A dev-console line that only makes the character stronger.
pub fn strength_help(line: &str) -> Result<DevCommand, String> {
    let c = d2_proto::dev::parse(line)?.ok_or("nothing to run")?;
    match c {
        DevCommand::Level(_)
        | DevCommand::LevelAdd(_)
        | DevCommand::StatPoints(_)
        | DevCommand::SkillPoints(_)
        | DevCommand::Gold(_)
        | DevCommand::Heal
        | DevCommand::Identify
        | DevCommand::Item { .. } => Ok(c),
        _ => Err(format!(
            "`{line}`: only level, statpts, skillpts, gold, heal, identify and item; \
             travel, quests and kills are played"
        )),
    }
}

/// Parses `line` when it starts with a player command's word.
pub fn parse(line: &str) -> Option<Result<Line, String>> {
    let w: Vec<&str> = line.split_whitespace().collect();
    let word = w.first()?.to_ascii_lowercase();
    // `press L 10 20` is the mouse button at a point.
    let point = matches!(w[1..], [_, x, y] if x.parse::<i32>().is_ok() && y.parse::<i32>().is_ok());
    let button = word == "press" && !point;
    (button || WORDS.contains(&word.as_str()))
        .then(|| parse_words(&word, &w[1..]).map_err(|e| format!("{word}: {e}")))
}

fn parse_words(word: &str, args: &[&str]) -> Result<Line, String> {
    let (args, max) = match args {
        [rest @ .., m, n] if m.eq_ignore_ascii_case("max") => {
            (rest, Some(n.parse().map_err(|_| "max SECONDS")?))
        }
        _ if cut(args, "max").1.is_some() => return Err("max SECONDS".into()),
        _ => (args, None),
    };
    let none = || {
        if args.is_empty() {
            Ok(())
        } else {
            Err(format!("takes no `{}`", args.join(" ")))
        }
    };
    let spec = |a: &[&str]| Spec::parse(&a.join(" "));
    let cmd = match word {
        "goto" => match args {
            ["level", rest @ ..] => Cmd::GotoLevel(text(rest, "the level")?),
            [x, y] if x.parse::<i32>().is_ok() && y.parse::<i32>().is_ok() => {
                let n = |s: &str| s.parse::<i32>().map_err(|e| e.to_string());
                Cmd::GotoPoint(n(x)?, n(y)?)
            }
            _ => Cmd::GotoUnit(spec(args)?),
        },
        "talk" => Cmd::Talk(spec(args)?),
        "choose" => Cmd::Choose(text(args, "the menu text")?),
        "leave" => {
            none()?;
            Cmd::Leave
        }
        "attack" => {
            let (who, skill) = cut(args, "with");
            Cmd::Attack {
                target: spec(who)?,
                skill: skill.map(|s| text(s, "the skill")).transpose()?,
            }
        }
        "clear" => {
            let (radius, skill) = match args {
                ["with", rest @ ..] => (20, Some(rest)),
                [] => (20, None),
                [r, rest @ ..] => {
                    let r = r.parse().map_err(|_| format!("`{r}`: not a radius"))?;
                    match rest {
                        [] => (r, None),
                        ["with", rest @ ..] => (r, Some(rest)),
                        _ => return Err("clear [RADIUS] [with SKILL]".into()),
                    }
                }
            };
            Cmd::Clear {
                radius,
                skill: skill.map(|s| text(s, "the skill")).transpose()?,
            }
        }
        "cast" => {
            let (skill, at) = cut(args, "at");
            Cmd::Cast {
                skill: text(skill, "the skill")?,
                at: at.map(spec).transpose()?,
            }
        }
        "pickup" => Cmd::Pickup(spec(args)?),
        "equip" => {
            let (item, slot) = cut(args, "on");
            let slot = match slot {
                None => None,
                Some([s]) => Some(self::slot(s).ok_or_else(|| {
                    let names: Vec<&str> = SLOTS.iter().map(|s| s.0).collect();
                    format!("`{s}`: one of {}", names.join(" "))
                })?),
                Some(_) => return Err("equip ITEM [on SLOT]".into()),
            };
            Cmd::Equip {
                item: spec(item)?,
                slot,
            }
        }
        "use" | "drink" => Cmd::Use(spec(args)?),
        "buy" => {
            let (item, count) = count(args);
            Cmd::Buy {
                item: spec(item)?,
                count,
            }
        }
        "sell" => Cmd::Sell(spec(args)?),
        "waypoint" => Cmd::Waypoint(text(args, "the level")?),
        "operate" => Cmd::Operate(spec(args)?),
        "learn" => {
            let (skill, count) = count(args);
            Cmd::Learn {
                skill: text(skill, "the skill")?,
                count,
            }
        }
        "spend" => {
            let (stat, count) = count(args);
            let stat = match stat {
                ["strength" | "str"] => 0,
                ["energy" | "ene"] => 1,
                ["dexterity" | "dex"] => 2,
                ["vitality" | "vit"] => 3,
                _ => return Err("strength, dexterity, vitality or energy, then a count".into()),
            };
            Cmd::Spend { stat, count }
        }
        "wait" => match args {
            ["until", rest @ ..] => {
                let check = text(rest, "the check")?;
                crate::app::repro::query::parse_check(&check)?;
                Cmd::WaitUntil(check)
            }
            [n] => Cmd::Wait(n.parse().map_err(|_| "SECONDS or until CHECK")?),
            _ => return Err("SECONDS or until CHECK".into()),
        },
        "look" => {
            none()?;
            Cmd::Look
        }
        "put" => {
            let (item, into) = cut(args, "into");
            Cmd::Put {
                item: spec(item)?,
                into: match into {
                    None => Into::Window,
                    Some([w]) if w.eq_ignore_ascii_case("inventory") => Into::Inventory,
                    Some(i) => Into::Item(spec(i)?),
                },
            }
        }
        "corpse" => {
            none()?;
            Cmd::Corpse
        }
        "unequip" => Cmd::Unequip(match args {
            [s] => match slot(s) {
                Some(b) => Off::Slot(b),
                None => Off::Item(spec(args)?),
            },
            _ => Off::Item(spec(args)?),
        }),
        "drop" => Cmd::Drop(spec(args)?),
        "assign" => {
            let (skill, hand) = cut(args, "to");
            let hand = match hand {
                Some(["left"]) => 0,
                Some(["right"]) => 1,
                _ => return Err("assign SKILL to left|right".into()),
            };
            Cmd::Assign {
                skill: text(skill, "the skill")?,
                hand,
            }
        }
        "press" => Cmd::Press(text(args, "the button")?),
        "dev" => Cmd::Help(strength_help(&text(args, "the line")?)?),
        _ => return Err("unknown".into()),
    };
    Ok(Line { cmd, max })
}
