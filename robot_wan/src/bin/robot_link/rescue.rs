use bytes::Bytes;
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
};
use webrtc::data_channel::RTCDataChannel;

// 固定转发给本机 sshd。认证和主机身份校验均由 SSH 两端完成。
pub fn attach(channel: Arc<RTCDataChannel>) {
    let (tx, mut rx) = mpsc::channel::<Bytes>(16);
    channel.on_message(Box::new(move |msg| {
        let tx = tx.clone();
        Box::pin(async move {
            if !msg.is_string {
                let _ = tx.send(msg.data).await;
            }
        })
    }));
    let (closed, mut closing) = tokio::sync::oneshot::channel();
    let mut closed = Some(closed);
    channel.on_close(Box::new(move || {
        if let Some(tx) = closed.take() {
            let _ = tx.send(());
        }
        Box::pin(async {})
    }));
    let weak = Arc::downgrade(&channel);
    tokio::spawn(async move {
        let Some(dc) = weak.upgrade() else { return };
        let pump = async {
            // OpenSSH 客户端连入后先发送版本串，避免提前消耗 sshd 的登录超时。
            let Some(hello) = rx.recv().await else {
                return Ok(());
            };
            let socket = TcpStream::connect("127.0.0.1:22").await?;
            let (mut read, mut write) = socket.into_split();
            write.write_all(&hello).await?;
            let upload = async {
                while let Some(chunk) = rx.recv().await {
                    write.write_all(&chunk).await?;
                }
                Ok::<_, anyhow::Error>(())
            };
            let download = async {
                let mut buf = [0; 8192];
                loop {
                    let n = read.read(&mut buf).await?;
                    if n == 0 {
                        return Ok::<_, anyhow::Error>(());
                    }
                    dc.send(&Bytes::copy_from_slice(&buf[..n])).await?;
                }
            };
            tokio::select! { r = upload => r, r = download => r }
        };
        tokio::select! {
            _ = &mut closing => return,
            result = pump => {
                if let Err(err) = result { let _ = dc.send_text(format!("本机 SSH：{err}")).await; }
            }
        }
        let _ = dc.close().await;
    });
}
