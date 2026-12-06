//! Deux moteurs sur loopback avec un faux RetroArch de chaque côté. Un redirecteur UDP intermédiaire
//! ajoute délai, gigue et perte pour montrer ce que le tunnel ajoute au trajet.

use retro_vwifi::crypto::Role;
use retro_vwifi::link::Link;
use retro_vwifi::tunnel::{run, Side};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Redirecteur UDP entre deux engines : délai aller `one_way_ms` + gigue 0..jitter_ms, perte `loss` (0..1).
fn impair(a_side: UdpSocket, b_side: UdpSocket, a_real: std::net::SocketAddr, b_real: std::net::SocketAddr, one_way_ms: u64, jitter_ms: u64, loss: f64, stop: Arc<AtomicBool>) {
    a_side.set_nonblocking(true).unwrap();
    b_side.set_nonblocking(true).unwrap();
    let mut heap: BinaryHeap<Reverse<(Instant, bool, Vec<u8>)>> = BinaryHeap::new();
    let mut rng = 0x9E3779B97F4A7C15u64;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut buf = [0u8; 2048];
    while !stop.load(Ordering::Relaxed) {
        // datagramme venant de A (reçu sur a_side) -> part vers B ; et inversement
        for (sock, to_b) in [(&a_side, true), (&b_side, false)] {
            while let Ok((n, _)) = sock.recv_from(&mut buf) {
                if next() < loss {
                    continue;
                }
                let delay = one_way_ms as f64 + next() * jitter_ms as f64;
                heap.push(Reverse((Instant::now() + Duration::from_micros((delay * 1000.0) as u64), to_b, buf[..n].to_vec())));
            }
        }
        while heap.peek().map(|Reverse((t, _, _))| *t <= Instant::now()).unwrap_or(false) {
            let Reverse((_, to_b, data)) = heap.pop().unwrap();
            if to_b {
                let _ = b_side.send_to(&data, b_real);
            } else {
                let _ = a_side.send_to(&data, a_real);
            }
        }
        thread::sleep(Duration::from_micros(200));
    }
}

fn scenario(one_way_ms: u64, jitter_ms: u64, loss: f64, rounds: usize) -> (Vec<f64>, bool) {
    let secret = [3u8; 32];
    let stop = Arc::new(AtomicBool::new(false));
    // Les engines parlent aux « faces » du redirecteur, pas directement entre eux.
    let host_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (host_addr, client_addr) = (host_sock.local_addr().unwrap(), client_sock.local_addr().unwrap());
    let face_a = UdpSocket::bind("127.0.0.1:0").unwrap(); // vue par le client : « l'hôte »
    let face_b = UdpSocket::bind("127.0.0.1:0").unwrap(); // vue par l'hôte : « le client »
    let (fa, fb) = (face_a.local_addr().unwrap(), face_b.local_addr().unwrap());
    {
        let stop = stop.clone();
        thread::spawn(move || impair(face_a, face_b, client_addr, host_addr, one_way_ms, jitter_ms, loss, stop));
    }

    // Faux RetroArch hôte : serveur TCP en écho avec un en-tête de 4 octets (numéro de tour).
    let fake_host = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_host_addr = fake_host.local_addr().unwrap();
    thread::spawn(move || {
        let (mut s, _) = fake_host.accept().unwrap();
        s.set_nodelay(true).unwrap();
        let mut b = [0u8; 150];
        while s.read_exact(&mut b).is_ok() {
            if s.write_all(&b[..80]).is_err() {
                break;
            }
        }
    });

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client_port = listener.local_addr().unwrap();

    let host_stop = stop.clone();
    let host = thread::spawn(move || {
        let mut link = Link::new(host_sock, fb, &secret, Role::Host, 1).unwrap();
        run(&mut link, Side::Host(fake_host_addr), &host_stop, &mut |_| {})
    });
    let client_stop = stop.clone();
    let client = thread::spawn(move || {
        let mut link = Link::new(client_sock, fa, &secret, Role::Client, 1).unwrap();
        run(&mut link, Side::Client(listener), &client_stop, &mut |_| {})
    });

    thread::sleep(Duration::from_millis(300));
    let mut c = TcpStream::connect(client_port).unwrap();
    c.set_nodelay(true).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut samples = Vec::new();
    let mut ok = true;
    for i in 0..rounds {
        let mut msg = [0u8; 150];
        msg[..4].copy_from_slice(&(i as u32).to_be_bytes());
        let t = Instant::now();
        c.write_all(&msg).unwrap();
        let mut reply = [0u8; 80];
        if c.read_exact(&mut reply).is_err() {
            ok = false;
            break;
        }
        samples.push(t.elapsed().as_secs_f64() * 1000.0);
        thread::sleep(Duration::from_millis(16));
    }
    stop.store(true, Ordering::Relaxed);
    drop(c);
    let _ = host.join();
    let _ = client.join();
    (samples, ok)
}

fn stats(s: &[f64]) -> (f64, f64, f64) {
    let mut v = s.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    (v[v.len() / 2], v[(v.len() as f64 * 0.99) as usize - 1], *v.last().unwrap())
}

#[test]
fn tunnel_carries_a_request_reply_loop_with_low_overhead() {
    let (s, ok) = scenario(0, 0, 0.0, 200);
    assert!(ok && s.len() == 200);
    let (med, p99, max) = stats(&s);
    println!("sans réseau ajouté : médiane {med:.2} ms, p99 {p99:.2} ms, max {max:.2} ms");
    assert!(med < 5.0, "le tunnel ajoute trop de latence : {med:.2} ms");
}

#[test]
fn tunnel_with_5ms_each_way_stays_close_to_the_wire_rtt() {
    let (s, ok) = scenario(5, 2, 0.0, 200);
    assert!(ok);
    let (med, p99, max) = stats(&s);
    println!("RTT réseau 10-14 ms : médiane {med:.2} ms, p99 {p99:.2} ms, max {max:.2} ms");
    assert!(med < 20.0);
}

#[test]
fn tunnel_recovers_from_loss_without_head_of_line_stall_of_200ms() {
    let (s, ok) = scenario(5, 2, 0.02, 300);
    assert!(ok, "des octets se sont perdus");
    let (med, p99, max) = stats(&s);
    println!("RTT 10-14 ms + 2 % de perte : médiane {med:.2} ms, p99 {p99:.2} ms, max {max:.2} ms");
    assert!(p99 < 100.0, "p99 {p99:.1} ms");
}
