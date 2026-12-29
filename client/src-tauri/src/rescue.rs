use tauri::{State, ipc::Channel};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{Mutex, mpsc},
};

#[derive(Default)]
pub struct Bridge(Mutex<Option<mpsc::Sender<Vec<u8>>>>);

// 一个端口只接受一次本机 SSH 连接。关闭发送端会同时唤醒 accept 和读写循环。
#[tauri::command]
pub async fn rescue_open(
    state: State<'_, Bridge>,
    output: Channel<Vec<u8>>,
) -> Result<u16, String> {
    open(&state, output).await
}

async fn open(state: &Bridge, output: Channel<Vec<u8>>) -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
    *state.0.lock().await = Some(tx);
    tokio::spawn(async move {
        let result = async {
            let (mut socket, _) = tokio::select! {
                conn = listener.accept() => conn?,
                _ = rx.recv() => return Ok(()),
            };
            drop(listener);
            let mut buf = [0u8; 8192];
            loop {
                tokio::select! {
                    n = socket.read(&mut buf) => {
                        let n = n?;
                        if n == 0 || output.send(buf[..n].to_vec()).is_err() { break; }
                    }
                    chunk = rx.recv() => match chunk {
                        Some(data) => socket.write_all(&data).await?,
                        None => break,
                    },
                }
            }
            Ok::<_, std::io::Error>(())
        }
        .await;
        if let Err(err) = result {
            eprintln!("SSH 救援连接结束：{err}");
        }
        let _ = output.send(Vec::new());
    });
    Ok(port)
}

#[tauri::command]
pub async fn rescue_write(state: State<'_, Bridge>, data: Vec<u8>) -> Result<(), String> {
    let tx = state.0.lock().await.clone().ok_or("救援连接已关闭")?;
    tx.send(data).await.map_err(|_| "本机 SSH 已断开".into())
}

#[tauri::command]
pub async fn rescue_close(state: State<'_, Bridge>) -> Result<(), String> {
    state.0.lock().await.take();
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn local_ssh_forwards_binary_and_closes() {
    use tauri::ipc::InvokeResponseBody;
    use tokio::net::TcpStream;

    let bridge = Bridge::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let output = Channel::new(move |body| {
        if let InvokeResponseBody::Json(data) = body {
            tx.send(serde_json::from_str::<Vec<u8>>(&data).unwrap()).unwrap();
        }
        Ok(())
    });
    let port = open(&bridge, output).await.unwrap();
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tcp.write_all(&[0, 255, 10]).await.unwrap();
    assert_eq!(rx.recv().await.unwrap(), [0, 255, 10]);
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    let sender = bridge.0.lock().await.take().unwrap();
    sender.send(vec![255, 0]).await.unwrap();
    drop(sender);
    let mut data = Vec::new();
    tcp.read_to_end(&mut data).await.unwrap();
    assert_eq!(data, [255, 0]);
    assert!(rx.recv().await.unwrap().is_empty());
}
