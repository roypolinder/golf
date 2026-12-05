// REST API (Laravel routes) and the locally stored profile.

import type { User } from "./types";

export const store = {
  token: localStorage.getItem("token") || "",
  user: null as User | null,
  name: localStorage.getItem("name") || "",
  color: localStorage.getItem("color") || "#ff4d6d",
  skin: localStorage.getItem("skin") || "solid",
  trail: localStorage.getItem("trail") || "sparkle",
  muted: localStorage.getItem("muted") === "1",
  save() {
    localStorage.setItem("token", this.token);
    localStorage.setItem("name", this.name);
    localStorage.setItem("color", this.color);
    localStorage.setItem("skin", this.skin);
    localStorage.setItem("trail", this.trail);
    localStorage.setItem("muted", this.muted ? "1" : "0");
  },
  level() {
    return this.user?.level ?? 1;
  },
};

export async function api<T = any>(path: string, body?: any): Promise<T> {
  const res = await fetch(path, {
    method: body === undefined ? "GET" : "POST",
    headers: { "content-type": "application/json", ...(store.token ? { authorization: `Bearer ${store.token}` } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  let data: any = null;
  try {
    data = await res.json();
  } catch {
    /* empty */
  }
  if (!res.ok) throw new Error(data?.error || `Request failed (${res.status})`);
  return data as T;
}

export async function loadMe() {
  if (!store.token) return null;
  try {
    const r = await api<{ user: User }>("/api/me");
    store.user = r.user;
    store.color = r.user.color;
    store.skin = r.user.skin;
    store.trail = r.user.trail;
    store.save();
    return r.user;
  } catch {
    store.token = "";
    store.user = null;
    store.save();
    return null;
  }
}
