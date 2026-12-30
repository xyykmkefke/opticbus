//! Minimal OpticBus client: acquire the camera lease, read telemetry, release.
//!
//! Run with a host already running (`optic-host` tray mode or the installed app):
//!   cargo run -p optic-client --example minimal_client
//!
//! The `LeaseGuard` releases the lease when it drops, so the host stops the camera even if
//! this program panics or is killed (the host also reclaims leases of dead processes).

use optic_client::{OpticClient, TelemetryReader};
use optic_protocol::Modality;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = match OpticClient::connect() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("no optic-host control pipe ({e}); start `optic-host` first");
            std::process::exit(1);
        }
    };
    let status = client.query_status()?;
    println!("host active modality: {:?} (lease {})", status.active_modality, status.lease_id);

    // HeadEye = face landmarks + gaze; use Modality::Hand or Modality::Guard for the others.
    // Higher-priority clients preempt lower ones; the guard turns into a `false` heartbeat.
    let mut lease = client.acquire(Modality::HeadEye)?;
    println!("lease #{} acquired for {:?}", lease.lease_id(), lease.modality());

    let reader = TelemetryReader::open()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut printed = 0;
    while Instant::now() < deadline && printed < 5 {
        if let Some(t) = reader.latest() {
            let face = t.faces[0];
            println!(
                "frame {} us: faces {} hands {} e2e {:.2} ms | primary valid {} conf {:.2} gaze uv ({:.3}, {:.3})",
                t.timestamp_us,
                t.face_count,
                t.hand_count,
                t.e2e_latency_us as f32 / 1000.0,
                face.valid,
                face.confidence,
                face.gaze_screen_uv[0],
                face.gaze_screen_uv[1],
            );
            printed += 1;
            if !lease.heartbeat()? {
                println!("lease was revoked (preempted or expired)");
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    lease.release();
    println!("lease released, camera back to idle");
    Ok(())
}
