export const API_URL = (
  process.env.EXPO_PUBLIC_API_URL ?? "http://localhost:8080"
).replace(/\/+$/, "");

export const theme = {
  bg: "#F8FAFC",
  card: "#FFFFFF",
  border: "#E2E8F0",
  text: "#0F172A",
  muted: "#64748B",
  primary: "#0F766E",
  primaryText: "#FFFFFF",
  danger: "#DC2626",
  badgeBg: "#CCFBF1",
  badgeText: "#115E59",
  radius: 10,
} as const;
