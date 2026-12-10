//! Rehearse commissioning a hybrid inverter that has a device profile.
//!
//! Serves one on 127.0.0.1:1502, built from its manufacturer's register
//! document: `kostal`, or `sungrow`. Then run
//! `hemsd device read 127.0.0.1 --port 1502`, or open Setup and enter that
//! address. The port has to be given for a Sungrow, whose own is 502.

use std::sync::{Arc, Mutex};

use ems_drv::modbus::map::Order;
use ems_drv::testing::FakeRegisters;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let device = match std::env::args().nth(1).as_deref() {
        None | Some("kostal") => FakeRegisters::kostal_plenticore(Order::Little),
        Some("sungrow") => FakeRegisters::sungrow_sh(),
        Some(_) => return Err("choose kostal or sungrow".into()),
    };
    let device = Arc::new(Mutex::new(device));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:1502").await?;
    println!("{}", listener.local_addr()?);
    loop {
        let (mut stream, _) = listener.accept().await?;
        let device = Arc::clone(&device);
        tokio::spawn(async move {
            let mut request = [0u8; 12];
            while stream.read_exact(&mut request).await.is_ok() {
                let answer = device.lock().expect("register lock").respond(&request);
                if stream.write_all(&answer).await.is_err() {
                    break;
                }
            }
        });
    }
}
