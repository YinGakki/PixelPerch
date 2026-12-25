//! Weather from Open-Meteo (free, no account). Asked only once the user has
//! typed a place; the place's name and position are all that is sent.

use serde_json::Value;

use super::sky::Sky;
use crate::calendar::dates::Day;
use crate::config::{TempUnit, WeatherSource};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net::{Net, url_encode};

/// Days shown after today.
pub const DAYS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct DayAhead {
    pub day: Day,
    pub sky: Sky,
    pub high: f32,
    pub low: f32,
}

/// Temperatures are in °C.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The place's own name, as the service spells it.
    pub place: String,
    /// Its country's two letters.
    pub country: String,
    pub now: f32,
    pub feels: f32,
    pub sky: Sky,
    pub words: &'static str,
    pub is_day: bool,
    /// Today, then the next `DAYS`.
    pub days: Vec<DayAhead>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    NoSuchPlace,
    Offline,
}

/// A WMO weather code's picture and words (in English: `tr` where shown).
pub fn describe(code: i64) -> (Sky, &'static str) {
    match code {
        0 => (Sky::Clear, k!("Clear sky")),
        1 => (Sky::Clear, k!("Mostly clear")),
        2 => (Sky::Partly, k!("Partly cloudy")),
        3 => (Sky::Cloudy, k!("Cloudy")),
        45 | 48 => (Sky::Fog, k!("Fog")),
        51..=57 => (Sky::Rain, k!("Drizzle")),
        61 | 63 | 66 => (Sky::Rain, k!("Rain")),
        65 | 67 => (Sky::Rain, k!("Heavy rain")),
        80..=82 => (Sky::Rain, k!("Showers")),
        71..=77 | 85 | 86 => (Sky::Snow, k!("Snow")),
        95..=99 => (Sky::Storm, k!("Thunderstorm")),
        _ => (Sky::Cloudy, k!("Cloudy")),
    }
}

/// "12°", in the user's unit.
pub fn degrees(celsius: f32, fahrenheit: bool) -> String {
    let t = if fahrenheit { celsius * 9.0 / 5.0 + 32.0 } else { celsius };
    // Never "-0°".
    format!("{}°", t.round() as i32)
}

/// "12°C": for the one that stands alone.
pub fn degrees_unit(celsius: f32, fahrenheit: bool) -> String {
    format!("{}{}", degrees(celsius, fahrenheit), if fahrenheit { 'F' } else { 'C' })
}

/// Where people read temperatures in °F.
const FAHRENHEIT: [&str; 12] = ["US", "PR", "GU", "VI", "AS", "MP", "BS", "KY", "LR", "PW", "FM", "MH"];

/// Whether to show °F: as chosen, or as they do in the place's country.
/// (Windows' region says little: many keep it American elsewhere.)
pub fn fahrenheit(unit: TempUnit, country: &str) -> bool {
    match unit {
        TempUnit::Celsius => false,
        TempUnit::Fahrenheit => true,
        TempUnit::Auto => FAHRENHEIT.contains(&country),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Place {
    name: String,
    country: String,
    at: (f64, f64),
}

fn parse_place(hit: &Value) -> Option<Place> {
    let text = |key| hit.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(Place { name: hit.get("name")?.as_str()?.to_string(), country: text("country_code"), at: (hit.get("latitude")?.as_f64()?, hit.get("longitude")?.as_f64()?) })
}

/// How many places of one name are asked for.
const MOST_PLACES: usize = 20;

/// A place found, and where it is: its county, region and country, as far
/// as they are known.
#[derive(Clone, Debug, PartialEq)]
struct Hit {
    place: Place,
    county: String,
    district: String,
    town: String,
    region: String,
    country: String,
}

impl Hit {
    /// From province down: "Ontario, Canada" or "广东, 深圳, 中国".
    fn whereabouts(&self, long: bool) -> String {
        let mut parts: Vec<&str> = Vec::new();
        let all = [
            self.region.as_str(),
            self.county.as_str(),
            if long { self.district.as_str() } else { "" },
            if long { self.town.as_str() } else { "" },
            self.country.as_str(),
        ];
        for s in all {
            if !s.is_empty() && parts.last().is_none_or(|last| !last.eq_ignore_ascii_case(s)) {
                parts.push(s);
            }
        }
        parts.join(", ")
    }

    /// Whether `rest` ("Ontario, Canada", "texas", "US") says it is this one.
    fn is_in(&self, rest: &str) -> bool {
        let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
        let names = [&self.region, &self.county, &self.district, &self.town, &self.country, &self.place.country];
        same(rest, &self.whereabouts(true)) || same(rest, &self.whereabouts(false)) || rest.split(',').all(|part| names.iter().any(|n| same(part, n)))
    }
}

/// The places in the service's answer, best match first.
fn parse_hits(v: &Value) -> Vec<Hit> {
    let hits = v.get("results").and_then(Value::as_array).into_iter().flatten();
    hits.filter_map(|h| {
        let text = |key| h.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        Some(Hit { place: parse_place(h)?, county: text("admin2"), district: text("admin3"), town: text("admin4"), region: text("admin1"), country: text("country") })
    })
    .collect()
}

/// What to call each of `hits` so that they can be told apart, starting with
/// `asked` as typed: it is looked up again by that name. One that can't be
/// told from another before it is left out.
fn labels(asked: &str, hits: &[Hit]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hits {
        let name = if h.place.name.is_empty() { asked } else { h.place.name.as_str() };
        let at = h.whereabouts(true);
        let label = if at.is_empty() { name.to_string() } else { format!("{name}, {at}") };
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out
}

/// "2026-12-07"
fn parse_day(s: &str) -> Option<Day> {
    let mut it = s.split('-');
    let day = Day { year: it.next()?.parse().ok()?, month: it.next()?.parse().ok()?, day: it.next()?.parse().ok()? };
    ((1..=12).contains(&day.month) && (1..=31).contains(&day.day)).then_some(day)
}

fn parse_report(place: Place, v: &Value) -> Option<Report> {
    let now = v.get("current")?;
    let num = |v: &Value, key: &str| v.get(key)?.as_f64().map(|n| n as f32);
    let (sky, words) = describe(now.get("weather_code")?.as_i64()?);
    let daily = v.get("daily")?;
    let col = |key: &str| daily.get(key).and_then(Value::as_array);
    let (dates, codes) = (col("time")?, col("weather_code")?);
    let (highs, lows) = (col("temperature_2m_max")?, col("temperature_2m_min")?);
    let days = (0..dates.len())
        .filter_map(|i| {
            Some(DayAhead {
                day: parse_day(dates[i].as_str()?)?,
                sky: describe(codes.get(i)?.as_i64()?).0,
                high: highs.get(i)?.as_f64()? as f32,
                low: lows.get(i)?.as_f64()? as f32,
            })
        })
        .collect();
    let is_day = now.get("is_day").and_then(Value::as_i64) != Some(0);
    Some(Report { place: place.name, country: place.country, now: num(now, "temperature_2m")?, feels: num(now, "apparent_temperature")?, sky, words, is_day, days })
}

/// The places called `name`; `None` without an answer.
fn geo_lang() -> &'static str {
    if crate::i18n::current().code().starts_with("zh") { "zh" } else { "en" }
}

fn search(net: &Net, name: &str, most: usize) -> windows::core::Result<Option<Vec<Hit>>> {
    let find = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count={most}&language={}&format=json",
        url_encode(name),
        geo_lang()
    );
    Ok(net.json(&find)?.map(|v| parse_hits(&v)))
}

/// The one place `asked` means: "London", or "London, Ontario, Canada" as
/// chosen from `find`'s list.
fn locate(net: &Net, asked: &str) -> windows::core::Result<Result<Place, Trouble>> {
    if let Some((name, rest)) = asked.split_once(',').filter(|(n, r)| !n.trim().is_empty() && !r.trim().is_empty()) {
        let Some(hits) = search(net, name.trim(), MOST_PLACES)? else { return Ok(Err(Trouble::Offline)) };
        if let Some(h) = hits.into_iter().find(|h| h.is_in(rest)) {
            return Ok(Ok(h.place));
        }
    }
    let Some(hits) = search(net, asked, 1)? else { return Ok(Err(Trouble::Offline)) };
    Ok(hits.into_iter().next().map(|h| h.place).ok_or(Trouble::NoSuchPlace))
}

fn wttr_place(v: &Value) -> Option<Place> {
    let area = v.get("nearest_area")?.as_array()?.first()?;
    let text = |key: &str| -> Option<String> {
        Some(area.get(key)?.as_array()?.first()?.get("value")?.as_str()?.to_string())
    };
    let name = text("areaName")?;
    let country = text("country").unwrap_or_default();
    let country = match country.as_str() {
        "United States" => "US",
        "United Kingdom" => "GB",
        "China" => "CN",
        _ => "",
    }
    .to_string();
    Some(Place { name, country, at: (0.0, 0.0) })
}

fn wttr_report(v: &Value) -> Option<Report> {
    let place = wttr_place(v)?;
    let now = v.get("current_condition")?.as_array()?.first()?;
    let n = |v: &Value, key: &str| -> Option<f32> { v.get(key)?.as_str()?.parse::<f32>().ok() };
    let code = now.get("weatherCode")?.as_str()?.parse::<i64>().ok()?;
    let (sky, words) = describe(wttr_code(code));
    let days = v.get("weather")?.as_array()?.iter().filter_map(|d| {
        let day = parse_day(d.get("date")?.as_str()?)?;
        let hours = d.get("hourly")?.as_array()?;
        let hour = hours.get(4).or_else(|| hours.first())?;
        let code = hour.get("weatherCode")?.as_str()?.parse::<i64>().ok()?;
        Some(DayAhead {
            day,
            sky: describe(wttr_code(code)).0,
            high: d.get("maxtempC")?.as_str()?.parse().ok()?,
            low: d.get("mintempC")?.as_str()?.parse().ok()?,
        })
    }).collect::<Vec<_>>();
    Some(Report {
        place: place.name,
        country: place.country,
        now: n(now, "temp_C")?,
        feels: n(now, "FeelsLikeC")?,
        sky,
        words,
        is_day: true,
        days,
    })
}

/// WorldWeatherOnline codes as wttr.in gives them.
fn wttr_code(code: i64) -> i64 {
    match code {
        113 => 0,
        116 => 2,
        119 | 122 => 3,
        143 | 248 | 260 => 45,
        200 | 386 | 389 | 392 | 395 => 95,
        179 | 227 | 230 | 317 | 320 | 362 | 365 | 374 | 377 => 71,
        323 | 326 | 329 | 332 | 335 | 338 | 368 | 371 => 71,
        296 | 299 | 302 | 356 | 359 => 61,
        176 | 263 | 266 | 293 | 353 => 80,
        _ => 3,
    }
}

/// wttr.in's place search (it accepts a name in the path).
fn wttr_look_up(asked: &str) -> windows::core::Result<Result<Report, Trouble>> {
    let net = Net::new()?;
    let city = asked.split(',').next().unwrap_or(asked).trim();
    let url = format!("https://wttr.in/{}?format=j1", url_encode(city));
    let v = net.json(&url)?;
    Ok(v.and_then(|v| wttr_report(&v)).ok_or(Trouble::NoSuchPlace))
}

/// MET Norway's symbol code, as the weather family we draw.
fn metno_code(symbol: &str) -> i64 {
    match symbol.split('_').next().unwrap_or(symbol) {
        "clearsky" => 0,
        "fair" => 1,
        "partlycloudy" => 2,
        "cloudy" => 3,
        "fog" => 45,
        "lightrain" => 61,
        "rain" => 63,
        "heavyrain" => 65,
        "lightrainshowers" => 80,
        "rainshowers" => 80,
        "heavyrainshowers" => 82,
        "lightsleet" | "sleet" => 66,
        "lightsnow" => 71,
        "snow" => 73,
        "snowshowers" => 85,
        "thunderstorm" => 95,
        _ => 3,
    }
}

fn metno_symbol(entry: &Value) -> Option<&str> {
    let data = entry.get("data")?;
    ["next_1_hours", "next_6_hours", "next_12_hours"].into_iter().find_map(|key| {
        data.get(key)?.get("summary")?.get("symbol_code")?.as_str()
    })
}

/// MET Norway's compact forecast: one current reading and some days of it.
fn parse_metno(place: Place, v: &Value) -> Option<Report> {
    let series = v.get("properties")?.get("timeseries")?.as_array()?;
    let first = series.first()?;
    let details = first.get("data")?.get("instant")?.get("details")?;
    let now = details.get("air_temperature")?.as_f64()? as f32;
    let symbol = metno_symbol(first).unwrap_or_default();
    let (sky, words) = describe(metno_code(symbol));
    let is_day = symbol.ends_with("_day") || symbol.ends_with("_polartwilight");
    let mut days: Vec<(String, f32, f32, &str)> = Vec::new();
    for entry in series {
        let time = entry.get("time")?.as_str()?;
        let day = time.get(0..10)?;
        let t = entry.get("data")?.get("instant")?.get("details")?.get("air_temperature")?.as_f64()? as f32;
        let sym = metno_symbol(entry).unwrap_or_default();
        let hour: u32 = time.get(11..13).and_then(|h| h.parse().ok()).unwrap_or(0);
        match days.iter_mut().find(|(d, ..)| d == day) {
            Some((_, low, high, pick)) => {
                *low = low.min(t);
                *high = high.max(t);
                if (11..=15).contains(&hour) {
                    *pick = sym;
                }
            }
            None => days.push((day.to_string(), t, t, sym)),
        }
    }
    let days = days.into_iter().filter_map(|(d, low, high, sym)| {
        Some(DayAhead { day: parse_day(&d)?, sky: describe(metno_code(sym)).0, high, low })
    }).collect();
    Some(Report { place: place.name, country: place.country, now, feels: now, sky, words, is_day, days })
}

fn metno_look_up(asked: &str) -> windows::core::Result<Result<Report, Trouble>> {
    let net = Net::new()?;
    let place = match locate(&net, asked)? {
        Ok(p) => p,
        Err(t) => return Ok(Err(t)),
    };
    let (lat, lon) = place.at;
    let url = format!("https://api.met.no/weatherapi/locationforecast/2.0/compact?lat={lat:.3}&lon={lon:.3}");
    Ok(net.json(&url)?.and_then(|v| parse_metno(place, &v)).ok_or(Trouble::Offline))
}

fn look_up(asked: &str) -> windows::core::Result<Result<Report, Trouble>> {
    let net = Net::new()?;
    let place = match locate(&net, asked)? {
        Ok(p) => p,
        Err(t) => return Ok(Err(t)),
    };
    let (lat, lon) = place.at;
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.2}&longitude={lon:.2}\
         &current=temperature_2m,apparent_temperature,weather_code,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days={}",
        DAYS + 1
    );
    Ok(net.json(&url)?.and_then(|v| parse_report(place, &v)).ok_or(Trouble::Offline))
}

/// Looks for the places called `asked` in the background; `AppEvent::Places`
/// brings what to call each (none when it couldn't be asked).
pub fn find(asked: String, tx: EventSender) {
    crate::net::spawn("places", move || {
        let found = Net::new().and_then(|net| search(&net, &asked, MOST_PLACES)).unwrap_or_else(|e| {
            log::debug(&format!("looking for a place failed: {:#010x}", e.code().0));
            None
        });
        let names = labels(&asked, &found.unwrap_or_default());
        tx.send(AppEvent::Places { asked, names });
    });
}

/// Asks in the background; `AppEvent::Weather` brings the answer.
pub fn fetch(place: String, source: WeatherSource, tx: EventSender) {
    crate::net::spawn("weather", move || {
        let answer = match source {
            WeatherSource::OpenMeteo => look_up(&place),
            WeatherSource::Wttr => wttr_look_up(&place),
            WeatherSource::MetNo => metno_look_up(&place),
        }
        .unwrap_or_else(|e| {
            log::debug(&format!("weather failed: {:#010x}", e.code().0));
            Err(Trouble::Offline)
        });
        tx.send(AppEvent::Weather { place, source, answer });
    });
}

/// Asks the network where this computer is, then looks that city up.
/// `AppEvent::Located` brings what to call the place.
pub fn locate_here(tx: EventSender) {
    crate::net::spawn("my location", move || {
        let found = (|| -> windows::core::Result<Option<String>> {
            let net = Net::new()?;
            let Some(v) = net.json("https://ipwho.is/?lang=zh-CN")? else { return Ok(None) };
            if v.get("success").and_then(Value::as_bool) != Some(true) {
                return Ok(None);
            }
            let city = v.get("city").and_then(Value::as_str).unwrap_or_default().trim().to_string();
            if city.is_empty() {
                return Ok(None);
            }
            let (lat, lon) = (
                v.get("latitude").and_then(Value::as_f64).unwrap_or(0.0),
                v.get("longitude").and_then(Value::as_f64).unwrap_or(0.0),
            );
            let Some(hits) = search(&net, &city, MOST_PLACES)? else { return Ok(None) };
            let near = hits.into_iter().min_by(|a, b| {
                let da = (a.place.at.0 - lat).powi(2) + (a.place.at.1 - lon).powi(2);
                let db = (b.place.at.0 - lat).powi(2) + (b.place.at.1 - lon).powi(2);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            });
            Ok(near.map(|h| labels(&city, std::slice::from_ref(&h)).into_iter().next().unwrap_or(city)))
        })()
        .unwrap_or_else(|e| {
            log::debug(&format!("my location failed: {:#010x}", e.code().0));
            None
        });
        tx.send(AppEvent::Located { place: found });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"current":{"time":"2026-12-06T21:00","temperature_2m":9.0,"apparent_temperature":7.1,"weather_code":3,"is_day":0},
        "daily":{"time":["2026-12-06","2026-12-07"],"weather_code":[3,61],"temperature_2m_max":[9.4,8.9],"temperature_2m_min":[8.7,-7.4]}}"#;

    fn london() -> Place {
        Place { name: "London".into(), country: "GB".into(), at: (51.5, -0.12) }
    }

    #[test]
    fn the_unit_is_the_places_own_unless_chosen() {
        assert!(!fahrenheit(TempUnit::Auto, "IN") && fahrenheit(TempUnit::Auto, "US") && !fahrenheit(TempUnit::Auto, ""));
        assert!(fahrenheit(TempUnit::Fahrenheit, "IN") && !fahrenheit(TempUnit::Celsius, "US"));
        assert_eq!((degrees_unit(19.4, false), degrees_unit(19.4, true)), ("19°C".into(), "67°F".into()));
    }

    #[test]
    fn the_wttr_answers_are_read_too() {
        let a: Value = serde_json::from_str(r#"{"nearest_area":[{"areaName":[{"value":"Beijing"}],"country":[{"value":"China"}]}],"current_condition":[{"FeelsLikeC":"8","temp_C":"10","weatherCode":"113"}],"weather":[{"date":"2026-12-25","maxtempC":"12","mintempC":"0","hourly":[{"weatherCode":"116"}]}]}"#).unwrap();
        let r = wttr_report(&a).unwrap();
        assert_eq!((r.place.as_str(), r.now, r.feels), ("Beijing", 10.0, 8.0));
        assert_eq!(r.days.len(), 1);
        assert_eq!((r.days[0].high, r.days[0].low), (12.0, 0.0));
        assert_eq!(wttr_code(113), 0);
    }

    #[test]
    fn reads_the_services_answer() {
        let r = parse_report(london(), &serde_json::from_str(ANSWER).unwrap()).unwrap();
        assert_eq!((r.place.as_str(), r.country.as_str()), ("London", "GB"));
        assert_eq!((r.now, r.feels, r.words, r.is_day), (9.0, 7.1, "Cloudy", false));
        assert_eq!(r.days[1], DayAhead { day: Day { year: 2026, month: 12, day: 7 }, sky: Sky::Rain, high: 8.9, low: -7.4 });
    }

    #[test]
    fn an_answer_without_a_place_or_weather_is_no_answer() {
        assert_eq!(parse_hits(&serde_json::json!({ "generationtime_ms": 0.1 })), vec![]);
        assert_eq!(parse_report(london(), &serde_json::json!({ "error": true })), None);
        let hit = serde_json::json!({ "results": [{ "name": "London", "country_code": "GB", "latitude": 51.5, "longitude": -0.12 }] });
        assert_eq!(parse_hits(&hit).into_iter().map(|h| h.place).collect::<Vec<_>>(), vec![london()]);
    }

    fn hit(county: &str, region: &str, country: &str, code: &str) -> Hit {
        Hit { place: Place { country: code.into(), ..london() }, county: county.into(), district: String::new(), town: String::new(), region: region.into(), country: country.into() }
    }

    #[test]
    fn places_of_one_name_are_told_apart_and_found_again_by_what_they_were_called() {
        let hits = [
            hit("Greater London", "England", "United Kingdom", "GB"),
            hit("", "Ontario", "Canada", "CA"),
            hit("Laurel", "Kentucky", "United States", "US"),
            hit("Pope", "Kentucky", "United States", "US"),
            hit("Pope", "Kentucky", "United States", "US"),
        ];
        let names = labels("London", &hits);
        assert_eq!(
            names,
            ["London, England, Greater London, United Kingdom", "London, Ontario, Canada", "London, Kentucky, Laurel, United States", "London, Kentucky, Pope, United States"]
        );
        for (i, name) in names.iter().enumerate() {
            let rest = name.split_once(',').unwrap().1;
            assert_eq!(hits.iter().position(|h| h.is_in(rest)), Some(i), "{name}");
        }
        // By hand, in fewer words.
        assert!(hits[1].is_in("ontario") && hits[1].is_in(" CA") && !hits[0].is_in("Ontario"));
        // Known by its name only.
        assert_eq!(labels("Atlantis", &[hit("", "", "", "")]), ["London"]);
    }

    #[test]
    fn degrees_round_in_either_unit() {
        assert_eq!(degrees(9.4, false), "9°");
        assert_eq!(degrees(-0.4, false), "0°");
        assert_eq!(degrees(0.0, true), "32°");
        assert_eq!(degrees(37.0, true), "99°");
    }

    #[test]
    fn unknown_codes_still_have_a_picture() {
        assert_eq!(describe(95).0, Sky::Storm);
        assert_eq!(describe(1234).0, Sky::Cloudy);
    }

    /// Network check, run by hand: `cargo test weather_for_a_big_city -- --ignored`.
    #[test]
    #[ignore]
    fn weather_for_a_big_city() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let r = look_up("London").unwrap().unwrap();
        assert_eq!((r.place.as_str(), r.country.as_str(), r.days.len()), ("London", "GB", DAYS + 1));
        assert_eq!(look_up("Qqzzxxyyvv").unwrap(), Err(Trouble::NoSuchPlace));
        let canada = look_up("London, Ontario, Canada").unwrap().unwrap();
        assert_eq!((canada.place.as_str(), canada.country.as_str()), ("London", "CA"));
        // A name that many Chinese towns have.
        let net = Net::new().unwrap();
        let hits = search(&net, "Chaoyang", MOST_PLACES).unwrap().unwrap();
        let names = labels("Chaoyang", &hits);
        assert!(names.len() > 1, "{} places", names.len());
        for name in names.iter().take(4) {
            assert!(look_up(name).unwrap().is_ok());
        }
    }
}
