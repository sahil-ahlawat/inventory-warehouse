import { FlashList } from "@shopify/flash-list";
import { router } from "expo-router";
import React, { useCallback, useEffect, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  RefreshControl,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { apiRequest } from "@/lib/api";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";
import type { LeadListResponse, LeadRecord } from "./types";

const STATUSES = ["all", "new", "contacted", "qualified", "won", "lost"] as const;

export function LeadListScreen() {
  const { me, logout } = useAuth();
  const [items, setItems] = useState<LeadRecord[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [status, setStatus] = useState<(typeof STATUSES)[number]>("all");
  const [search, setSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);

  const loadPage = useCallback(
    async (cursor: string | null, reset: boolean) => {
      const qs = new URLSearchParams({ limit: "30" });
      if (status !== "all") qs.set("status", status);
      if (search.trim()) qs.set("search", search.trim());
      if (cursor) qs.set("cursor", cursor);

      const data = await apiRequest<LeadListResponse>(`/api/v1/leads?${qs.toString()}`);
      setItems((prev) => (reset ? data.items : [...prev, ...data.items]));
      setNextCursor(data.next_cursor);
    },
    [search, status],
  );

  useEffect(() => {
    setLoading(true);
    loadPage(null, true).finally(() => setLoading(false));
  }, [loadPage]);

  const onRefresh = async () => {
    setRefreshing(true);
    try {
      await loadPage(null, true);
    } finally {
      setRefreshing(false);
    }
  };

  const onEndReached = async () => {
    if (!nextCursor || loadingMore || loading) return;
    setLoadingMore(true);
    try {
      await loadPage(nextCursor, false);
    } finally {
      setLoadingMore(false);
    }
  };

  return (
    <View style={styles.container}>
      <View style={styles.header}>
        <View>
          <Text style={styles.title}>Leads</Text>
          <Text style={styles.meta}>
            {me?.active_account.plan_name ?? "Plan"} · Last {me?.active_account.action_log_limit ?? 0} actions
          </Text>
        </View>
        <Pressable onPress={logout} style={styles.logoutBtn}>
          <Text style={styles.logoutText}>Sign Out</Text>
        </Pressable>
      </View>

      <TextInput
        style={styles.search}
        placeholder="Search email, name, phone, company..."
        placeholderTextColor={theme.muted}
        value={search}
        onChangeText={setSearch}
        returnKeyType="search"
      />

      <View style={styles.chips}>
        {STATUSES.map((s) => (
          <Pressable
            key={s}
            onPress={() => setStatus(s)}
            style={[styles.chip, status === s && styles.chipActive]}
          >
            <Text style={[styles.chipText, status === s && styles.chipTextActive]}>
              {s.toUpperCase()}
            </Text>
          </Pressable>
        ))}
      </View>

      {loading ? (
        <View style={styles.center}>
          <ActivityIndicator color={theme.primary} />
        </View>
      ) : (
        <FlashList
          data={items}
          keyExtractor={(item) => item.lead_id}
          refreshControl={<RefreshControl refreshing={refreshing} onRefresh={onRefresh} />}
          onEndReached={onEndReached}
          onEndReachedThreshold={0.4}
          ListEmptyComponent={
            <Text style={styles.empty}>No leads found. Connect an integration or add a lead.</Text>
          }
          ListFooterComponent={
            loadingMore ? <ActivityIndicator style={{ padding: 16 }} color={theme.primary} /> : null
          }
          renderItem={({ item }) => (
            <Pressable
              style={styles.card}
              onPress={() =>
                router.push({ pathname: "/leads/[id]", params: { id: item.lead_id } })
              }
            >
              <View style={styles.cardRow}>
                <Text style={styles.name}>{item.name || item.email || "Unnamed Lead"}</Text>
                <View style={styles.badge}>
                  <Text style={styles.badgeText}>{item.status}</Text>
                </View>
              </View>
              {item.email ? <Text style={styles.detail}>{item.email}</Text> : null}
              <Text style={styles.sub}>
                {item.company ? `${item.company} · ` : ""}
                {item.source} · {new Date(item.created_at).toLocaleDateString()}
              </Text>
            </Pressable>
          )}
        />
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1, backgroundColor: theme.bg, paddingHorizontal: 16, paddingTop: 12 },
  header: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", marginBottom: 12 },
  title: { fontSize: 24, fontWeight: "700", color: theme.text },
  meta: { fontSize: 12, color: theme.muted, marginTop: 2 },
  logoutBtn: { paddingHorizontal: 10, paddingVertical: 6 },
  logoutText: { color: theme.danger, fontSize: 13, fontWeight: "600" },
  search: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 14,
    color: theme.text,
    marginBottom: 10,
  },
  chips: { flexDirection: "row", flexWrap: "wrap", gap: 6, marginBottom: 12 },
  chip: {
    paddingHorizontal: 10,
    paddingVertical: 5,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: theme.border,
    backgroundColor: theme.card,
  },
  chipActive: { backgroundColor: theme.primary, borderColor: theme.primary },
  chipText: { fontSize: 11, fontWeight: "600", color: theme.muted },
  chipTextActive: { color: theme.primaryText },
  card: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    padding: 14,
    marginBottom: 10,
  },
  cardRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center" },
  name: { fontSize: 16, fontWeight: "600", color: theme.text, flex: 1, marginRight: 8 },
  badge: {
    backgroundColor: theme.badgeBg,
    borderRadius: 999,
    paddingHorizontal: 8,
    paddingVertical: 2,
  },
  badgeText: { fontSize: 11, fontWeight: "700", color: theme.badgeText, textTransform: "uppercase" },
  detail: { fontSize: 13, color: theme.text, marginTop: 4 },
  sub: { fontSize: 12, color: theme.muted, marginTop: 4 },
  center: { flex: 1, justifyContent: "center", alignItems: "center" },
  empty: { textAlign: "center", color: theme.muted, marginTop: 40, fontSize: 14 },
});
