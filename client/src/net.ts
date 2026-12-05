// WebSocket client with automatic reconnect. A room seat is remembered (code + key) so a
// dropped connection, a deploy or a server restart puts you straight back in your room.

type Handler = (m: any) => void;

export class Net {
  ws: WebSocket | null = null;
  handlers = new Set<Handler>();
  hello: () => any;
  seat: { code: string; key: string } | null = null;
  wantRoom: { code: string } | null = null;
  connected = false;
  retry = 0;
  rtt = 0;
  private pingTimer = 0;
  private reconnectTimer = 0;
  onStatus: (s: "online" | "connecting" | "offline") => void = () => {};

  constructor(hello: () => any) {
    this.hello = hello;
    const saved = sessionStorage.getItem("seat");
    if (saved) this.seat = JSON.parse(saved);
  }

  connect() {
    clearTimeout(this.reconnectTimer);
    const proto = location.protocol === "https:" ? "wss" : "ws";
    const ws = new WebSocket(`${proto}://${location.host}/ws`);
    this.ws = ws;
    this.onStatus("connecting");
    ws.onopen = () => {
      this.connected = true;
      this.retry = 0;
      this.onStatus("online");
      this.send(this.hello());
      if (this.seat) this.send({ t: "join", code: this.seat.code, key: this.seat.key });
      else if (this.wantRoom) this.send({ t: "join", code: this.wantRoom.code });
      clearInterval(this.pingTimer);
      this.pingTimer = window.setInterval(() => this.send({ t: "ping", c: performance.now() }), 4000);
    };
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.t === "pong") this.rtt = performance.now() - m.c;
      if (m.t === "joined") this.pendingKey = m.key;
      if (m.t === "room" && this.pendingKey) {
        this.seat = { code: m.code, key: this.pendingKey };
        this.pendingKey = "";
        this.wantRoom = null;
        sessionStorage.setItem("seat", JSON.stringify(this.seat));
      }
      if (m.t === "migrate") {
        // the server is being updated: reconnect to the new version
        ws.close();
        return;
      }
      if (m.t === "elsewhere") {
        // the room is finishing on the previous server version: try again shortly
        setTimeout(() => this.ws === ws && this.seat && this.send({ t: "join", code: this.seat.code, key: this.seat.key }), 2000);
      }
      if (m.t === "err" && m.code === "notfound") this.clearSeat();
      if (m.t === "kicked") this.clearSeat();
      for (const h of this.handlers) h(m);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.connected = false;
      clearInterval(this.pingTimer);
      this.onStatus("offline");
      const delay = Math.min(3000, 250 * 2 ** this.retry++);
      this.reconnectTimer = window.setTimeout(() => this.connect(), delay);
    };
  }

  pendingKey = "";

  send(m: any) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(m));
  }

  create(settings: any) {
    this.clearSeat();
    this.wantRoom = null;
    this.send({ t: "create", settings });
  }

  join(code: string) {
    this.clearSeat();
    this.wantRoom = { code };
    this.send({ t: "join", code });
  }

  leave() {
    this.send({ t: "leave" });
    this.clearSeat();
    this.wantRoom = null;
  }

  clearSeat() {
    this.seat = null;
    sessionStorage.removeItem("seat");
  }

  on(h: Handler) {
    this.handlers.add(h);
    return () => this.handlers.delete(h);
  }

  /// re-send hello (after logging in / changing looks)
  refreshHello() {
    this.send(this.hello());
  }
}
