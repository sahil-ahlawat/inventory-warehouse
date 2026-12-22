import React from "react";
import { StyleSheet, Text, View } from "react-native";
import { theme } from "@/lib/config";
import type { LeadActionRecord } from "./types";

interface Props {
  planCode: string;
  actionLogLimit: number;
  items: LeadActionRecord[];
}

export function ActionHistoryList({ planCode, actionLogLimit, items }: Props) {
  return (
    <View style={styles.section}>
      <View style={styles.headerRow}>
        <Text style={styles.heading}>Action History</Text>
        <View style={styles.planBadge}>
          <Text style={styles.planText}>
            {planCode.toUpperCase()} · Last {actionLogLimit} actions
          </Text>
        </View>
      </View>

      {items.length === 0 ? (
        <Text style={styles.empty}>No actions recorded yet.</Text>
      ) : (
        items.map((a) => (
          <View key={`${a.seq}`} style={styles.item}>
            <View style={styles.itemTop}>
              <Text style={styles.action}>{a.action}</Text>
              <Text style={styles.time}>{new Date(a.created_at).toLocaleString()}</Text>
            </View>
            <Text style={styles.actor}>
              Actor: {a.actor_type} · Source: {a.source}
            </Text>
            <Text style={styles.diff} numberOfLines={4}>
              {a.diff}
            </Text>
          </View>
        ))
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  section: { marginTop: 18 },
  headerRow: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    marginBottom: 10,
  },
  heading: { fontSize: 17, fontWeight: "700", color: theme.text },
  planBadge: {
    backgroundColor: theme.badgeBg,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 3,
  },
  planText: { fontSize: 11, fontWeight: "700", color: theme.badgeText },
  empty: { color: theme.muted, fontSize: 13 },
  item: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    padding: 12,
    marginBottom: 8,
  },
  itemTop: { flexDirection: "row", justifyContent: "space-between", marginBottom: 4 },
  action: { fontSize: 13, fontWeight: "700", color: theme.primary, textTransform: "uppercase" },
  time: { fontSize: 11, color: theme.muted },
  actor: { fontSize: 12, color: theme.muted, marginBottom: 4 },
  diff: { fontSize: 12, color: theme.text, fontFamily: "monospace" },
});
