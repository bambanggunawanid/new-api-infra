use std::io;

use data_encoding::BASE64;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

use super::{Mail, PASSWORD, SmtpStage, SmtpTls, SmtpTrouble, State, USER};

const LONGEST_LINE: u64 = 64 << 10;
const MOST_BYTES: usize = 32 << 20;

/// Any connection, encrypted or not.
trait Wire: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Wire for T {}

pub(super) async fn serve(state: &State, socket: TcpStream, acceptor: Option<TlsAcceptor>) -> io::Result<()> {
    let wire: Box<dyn Wire> = match (&acceptor, state.tls) {
        (Some(acceptor), SmtpTls::Implicit) => Box::new(acceptor.accept(socket).await?),
        _ => Box::new(socket),
    };
    let mut talk = Talk { state, secure: state.tls == SmtpTls::Implicit, wire: BufReader::new(wire), logged_in: false };
    if talk.passes(SmtpStage::Connect).await? {
        talk.say("220 mock.example.test ESMTP").await?;
    } else {
        return Ok(());
    }
    if talk.converse().await? == Next::StartTls
        && let Some(acceptor) = acceptor
    {
        talk.wire = BufReader::new(Box::new(acceptor.accept(talk.wire.into_inner()).await?));
        talk.secure = true;
        talk.logged_in = false;
        talk.converse().await?;
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum Next {
    Over,
    StartTls,
}

struct Talk<'a> {
    state: &'a State,
    wire: BufReader<Box<dyn Wire>>,
    secure: bool,
    logged_in: bool,
}

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "broken off, as the script says")
}

/// The address between the angle brackets.
fn address(line: &str) -> Option<String> {
    let (_, rest) = line.split_once('<')?;
    rest.split_once('>').map(|(address, _)| address.to_owned())
}

impl Talk<'_> {
    async fn say(&mut self, line: &str) -> io::Result<()> {
        self.wire.write_all(format!("{line}\r\n").as_bytes()).await?;
        self.wire.flush().await
    }

    /// The next line without its end; `None` when the client has gone.
    async fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        (&mut self.wire).take(LONGEST_LINE).read_until(b'\n', &mut line).await?;
        if line.pop() != Some(b'\n') {
            return Ok(None);
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(Some(line))
    }

    /// Meets the trouble of a stage. `false`: the client was refused and may go on with something else.
    async fn passes(&mut self, stage: SmtpStage) -> io::Result<bool> {
        match self.state.take(stage) {
            None | Some(SmtpTrouble::LoseAnswer) => {}
            Some(SmtpTrouble::Slow(time)) => tokio::time::sleep(time).await,
            Some(SmtpTrouble::Hold(gate)) => gate.pass().await,
            Some(SmtpTrouble::BreakOff) => return Err(broken()),
            Some(SmtpTrouble::Refuse(code, text)) => {
                self.say(&format!("{code} {text}")).await?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn converse(&mut self) -> io::Result<Next> {
        let mut from: Option<String> = None;
        let mut to: Vec<String> = Vec::new();
        while let Some(line) = self.line().await? {
            let line = String::from_utf8_lossy(&line).into_owned();
            let verb = line.split([' ', ':']).next().unwrap_or_default().to_ascii_uppercase();
            let ready = (self.secure || self.state.tls == SmtpTls::Off) && (self.logged_in || !self.state.needs_login);
            match verb.as_str() {
                "EHLO" => self.hello().await?,
                "HELO" | "NOOP" => self.say("250 OK").await?,
                "STARTTLS" if self.state.tls == SmtpTls::StartTls && !self.secure => {
                    self.say("220 Go ahead").await?;
                    return Ok(Next::StartTls);
                }
                "AUTH" => self.login(&line).await?,
                "MAIL" if !ready => self.say("530 5.7.0 Authentication required").await?,
                "MAIL" => {
                    if self.passes(SmtpStage::Sender).await? {
                        from = address(&line);
                        to.clear();
                        let known = from.is_some();
                        self.say(if known { "250 2.1.0 OK" } else { "501 5.1.7 Bad sender" }).await?;
                    }
                }
                "RCPT" if from.is_none() => self.say("503 5.5.1 MAIL first").await?,
                "RCPT" => {
                    if self.passes(SmtpStage::Recipient).await? {
                        match address(&line).filter(|address| address.contains('@')) {
                            Some(address) => {
                                to.push(address);
                                self.say("250 2.1.5 OK").await?;
                            }
                            None => self.say("501 5.1.3 Bad recipient").await?,
                        }
                    }
                }
                "DATA" if to.is_empty() => self.say("503 5.5.1 RCPT first").await?,
                "DATA" => {
                    if self.passes(SmtpStage::Data).await? {
                        self.say("354 End with a dot on its own line").await?;
                        let Some(raw) = self.content().await? else { return Ok(Next::Over) };
                        self.finish(Mail::new(from.take().unwrap_or_default(), std::mem::take(&mut to), raw)).await?;
                    }
                }
                "RSET" => {
                    from = None;
                    to.clear();
                    self.say("250 OK").await?;
                }
                "QUIT" => {
                    self.say("221 2.0.0 Bye").await?;
                    return Ok(Next::Over);
                }
                _ => self.say("502 5.5.2 Command not known").await?,
            }
        }
        Ok(Next::Over)
    }

    async fn hello(&mut self) -> io::Result<()> {
        let mut offers = vec!["mock.example.test", "8BITMIME", "SMTPUTF8", "SIZE 33554432"];
        if self.state.tls == SmtpTls::StartTls && !self.secure {
            offers.push("STARTTLS");
        } else {
            offers.push("AUTH PLAIN LOGIN");
        }
        let last = offers.len() - 1;
        for (at, offer) in offers.into_iter().enumerate() {
            self.say(&format!("250{}{offer}", if at == last { ' ' } else { '-' })).await?;
        }
        Ok(())
    }

    async fn login(&mut self, line: &str) -> io::Result<()> {
        if self.state.tls == SmtpTls::StartTls && !self.secure {
            return self.say("538 5.7.11 Encryption required").await;
        }
        if !self.passes(SmtpStage::Login).await? {
            return Ok(());
        }
        let mut words = line.split(' ').skip(1);
        let (user, password) = match (words.next().map(str::to_ascii_uppercase).as_deref(), words.next()) {
            (Some("PLAIN"), Some(first)) => {
                let text = decode(first);
                let mut parts = text.split('\0').skip(1).map(str::to_owned);
                (parts.next().unwrap_or_default(), parts.next().unwrap_or_default())
            }
            (Some("LOGIN"), first) => {
                let user = match first {
                    Some(first) => decode(first),
                    None => self.ask("VXNlcm5hbWU6").await?,
                };
                (user, self.ask("UGFzc3dvcmQ6").await?)
            }
            _ => return self.say("504 5.5.4 Not known").await,
        };
        self.logged_in = user == USER && password == PASSWORD;
        let answer = if self.logged_in { "235 2.7.0 Accepted" } else { "535 5.7.8 Wrong user or password" };
        self.say(answer).await
    }

    async fn ask(&mut self, question: &str) -> io::Result<String> {
        self.say(&format!("334 {question}")).await?;
        let line = self.line().await?.ok_or_else(broken)?;
        Ok(decode(&String::from_utf8_lossy(&line)))
    }

    /// The mail up to the line with a dot; `None` when the client went away before it.
    async fn content(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut raw = Vec::new();
        while let Some(line) = self.line().await? {
            if line == b"." {
                return Ok(Some(raw));
            }
            // A dot at the beginning of a line was doubled by the client.
            raw.extend_from_slice(line.strip_prefix(b".").unwrap_or(&line));
            raw.extend_from_slice(b"\r\n");
            if raw.len() > MOST_BYTES {
                return Err(broken());
            }
        }
        Ok(None)
    }

    async fn finish(&mut self, mail: Mail) -> io::Result<()> {
        match self.state.take(SmtpStage::Content) {
            Some(SmtpTrouble::Refuse(code, text)) => return self.say(&format!("{code} {text}")).await,
            Some(SmtpTrouble::BreakOff) => return Err(broken()),
            Some(SmtpTrouble::LoseAnswer) => {
                self.state.keep(mail);
                return Err(broken());
            }
            Some(SmtpTrouble::Slow(time)) => tokio::time::sleep(time).await,
            Some(SmtpTrouble::Hold(gate)) => gate.pass().await,
            None => {}
        }
        self.state.keep(mail);
        self.say("250 2.0.0 Queued as mock").await
    }
}

fn decode(text: &str) -> String {
    BASE64.decode(text.trim().as_bytes()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}
