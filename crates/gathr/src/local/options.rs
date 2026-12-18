//! Per-model native arguments, stored in the existing settings table.
use crate::Error;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

fn key(model: &str) -> String {
    format!("local_model.{model}.extra_args")
}
pub fn get(conn: &Connection, model: &str) -> Result<String, Error> {
    Ok(conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [key(model)],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default())
}
pub fn save(conn: &Connection, model: &str, value: &str) -> Result<(), Error> {
    if value.is_empty() {
        clear(conn, model)?;
    } else {
        conn.execute("INSERT INTO settings (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key(model),value])?;
    }
    Ok(())
}
pub fn clear(conn: &Connection, model: &str) -> Result<(), Error> {
    conn.execute("DELETE FROM settings WHERE key=?1", [key(model)])?;
    Ok(())
}

pub fn split(text: &str) -> Result<Vec<String>, Error> {
    let mut args = Vec::new();
    let mut value = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quote != Some('\'')
                && chars
                    .peek()
                    .is_some_and(|next| *next == '"' || *next == '\\') =>
            {
                value.push(chars.next().expect("peeked character"));
                started = true;
            }
            '\'' | '"' if quote.is_none() => {
                quote = Some(c);
                started = true;
            }
            c if Some(c) == quote => quote = None,
            c if c.is_whitespace() && quote.is_none() => {
                if started {
                    args.push(std::mem::take(&mut value));
                    started = false;
                }
            }
            c => {
                value.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(Error::Refused("Unclosed quote".into()));
    }
    if started {
        args.push(value);
    }
    Ok(args)
}

pub fn checked(program: &Path, text: &str) -> Result<Vec<String>, Error> {
    let args = split(text)?
        .into_iter()
        .flat_map(|arg| {
            if arg.starts_with('-')
                && let Some((flag, value)) = arg.split_once('=')
            {
                vec![flag.to_string(), value.to_string()]
            } else {
                vec![arg]
            }
        })
        .collect::<Vec<_>>();
    if args.is_empty() {
        return Ok(args);
    }
    let env = crate::platform::env::fresh(std::env::vars_os().collect()).vars;
    let result = crate::run::blocking(
        program,
        &["--help"],
        program.parent().unwrap_or(Path::new(".")),
        &env,
        Duration::from_secs(15),
    )
    .map_err(Error::Other)?;
    if result.code != Some(0) {
        return Err(Error::Refused("llama.cpp options could not be read".into()));
    }
    validate(&args, &format!("{}\n{}", result.out, result.err))?;
    if let Some(context) = value(&args, &["--ctx-size", "-c"])
        && context.parse::<u32>().ok().filter(|n| *n > 0).is_none()
    {
        return Err(Error::Refused("Context must be a positive integer".into()));
    }
    Ok(args)
}

fn validate(args: &[String], help: &str) -> Result<(), Error> {
    let mut aliases = HashMap::new();
    for line in help
        .lines()
        .filter(|line| line.starts_with('-') && !line.starts_with("---"))
    {
        let flags: Vec<_> = line
            .split_whitespace()
            .map(|word| word.trim_end_matches(','))
            .take_while(|word| word.starts_with('-'))
            .collect();
        let Some(canonical) = flags.iter().find(|f| f.starts_with("--")) else {
            continue;
        };
        let suffix = line
            .rsplit_once(*flags.last().expect("option alias"))
            .expect("alias in line")
            .1;
        let parameters = suffix
            .strip_prefix(' ')
            .filter(|s| !s.starts_with(' '))
            .map(|s| s.split_once("  ").map_or(s, |(parameters, _)| parameters))
            .unwrap_or_default();
        let mut depth = 0_u32;
        let mut values = 0_usize;
        let mut token = false;
        for c in parameters.chars() {
            if c.is_whitespace() && depth == 0 {
                token = false;
                continue;
            }
            if !token {
                values += 1;
                token = true;
            }
            match c {
                '<' | '[' | '{' => depth += 1,
                '>' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        for flag in &flags {
            aliases.insert(*flag, (*canonical, values));
        }
    }
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
        let Some((canonical, values)) = aliases.get(flag) else {
            return Err(Error::Refused(format!("Unknown llama.cpp option: {flag}")));
        };
        if matches!(
            *canonical,
            "--host"
                | "--port"
                | "--api-key"
                | "--api-key-file"
                | "--model"
                | "--model-url"
                | "--hf-repo"
                | "--hf-file"
                | "--hf-token"
                | "--hf-token-file"
                | "--spec-draft-hf"
                | "--mmproj-url"
                | "--rpc"
                | "--parallel"
                | "--api-prefix"
                | "--ssl-key-file"
                | "--ssl-cert-file"
                | "--models-dir"
                | "--models-preset"
                | "--models-max"
                | "--agent"
                | "--tools"
                | "--mcp-servers"
                | "--tools-runtime"
                | "--alias"
                | "--help"
                | "--version"
                | "--list-devices"
                | "--completion-bash"
        ) {
            return Err(Error::Refused(format!("Gathr manages {canonical}")));
        }
        if inline.is_some_and(str::is_empty) || (inline.is_some() && *values == 0) {
            return Err(Error::Refused(format!("Invalid value for {flag}")));
        }
        let remaining = values.saturating_sub(usize::from(inline.is_some()));
        for offset in 1..=remaining {
            if args
                .get(index + offset)
                .filter(|v| !v.is_empty() && (!v.starts_with('-') || v.parse::<f64>().is_ok()))
                .is_none()
            {
                return Err(Error::Refused(format!("Missing value for {flag}")));
            }
        }
        index += remaining + 1;
    }
    Ok(())
}

pub fn value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    args.iter().enumerate().rev().find_map(|(i, arg)| {
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        names
            .contains(&name)
            .then(|| inline.or_else(|| args.get(i + 1).map(String::as_str)))
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_endpoints_cannot_be_overridden_through_aliases_or_equal_values() {
        let help = concat!(
            "--host HOST\n-p, --port PORT\n--api-key KEY\n-k, --api-key-file FILE\n-t, --threads N\n",
            "--rpc SERVERS\n--spec-draft-hf, -hfd, --hf-repo-draft REPO\n--mmproj-url URL"
        );
        for text in [
            "--host=0.0.0.0",
            "-p 1234",
            "--api-key wrong",
            "-k keys.txt",
            "--rpc remote:5000",
            "-hfd repo/model",
            "--mmproj-url https://example.test/projector",
        ] {
            assert!(validate(&split(text).unwrap(), help).is_err());
        }
        assert!(validate(&split("--threads 4").unwrap(), help).is_ok());
        for text in ["--threads", "--threads=", "--threads --host localhost"] {
            assert!(validate(&split(text).unwrap(), help).is_err());
        }
        assert!(validate(&split("--threads=-1").unwrap(), help).is_ok());
        assert_eq!(
            split("--path \"D:\\model folder\\file\" --name 'two words'").unwrap(),
            vec!["--path", "D:\\model folder\\file", "--name", "two words"]
        );
    }
}
