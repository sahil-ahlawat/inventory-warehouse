import { router, useFocusEffect, useLocalSearchParams } from "expo-router";
import React, { useCallback, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { apiRequest } from "@/lib/api";
import { theme } from "@/lib/config";
import { ActionHistoryList } from "./ActionHistoryList";
import type { LeadActionsResponse, LeadRecord } from "./types";

export function LeadDetailScreen() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const [lead, setLead] = useState<LeadRecord | null>(null);
  const [actions, setActions] = useState<LeadActionsResponse | null>(null);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async () => {
    if (!id) return;
    setLoading(true);
    try {
      const [leadRes, actionsRes] = await Promise.all([
        apiRequest<LeadRecord>(`/api/v1/leads/${id}`),
        apiRequest<LeadActionsResponse>(`/api/v1/leads/${id}/actions`),
      ]);
      setLead(leadRes);
      setActions(actionsRes);
    } catch (err) {
      Alert.alert("Error", err instanceof Error ? err.message : "Could not load lead");
    } finally {
      setLoading(false);
    }
  }, [id]);

  useFocusEffect(
    useCallback(() => {
      load();
    }, [load]),
  );

  if (loading) {
    return (
      <View style={styles.center}>
        <ActivityIndicator color={theme.primary} />
      </View>
    );
  }

  if (!lead) {
    return (
      <View style={styles.center}>
        <Text style={{ color: theme.muted }}>Lead not found.</Text>
      </View>
    );
  }

  return (
    <ScrollView contentContainerStyle={styles.container}>
      <View style={styles.card}>
        <View style={styles.row}>
          <Text style={styles.name}>{lead.name || lead.email || "Unnamed Lead"}</Text>
          <View style={styles.badge}>
            <Text style={styles.badgeText}>{lead.status}</Text>
          </View>
        </View>
        <Text style={styles.field}>Email: {lead.email || "—"}</Text>
        <Text style={styles.field}>Phone: {lead.phone || "—"}</Text>
        <Text style={styles.field}>Company: {lead.company || "—"}</Text>
        <Text style={styles.field}>Source: {lead.source}</Text>
        <Text style={styles.field}>External ID: {lead.external_id || "—"}</Text>
        <Text style={styles.field}>
          Updated: {new Date(lead.updated_at).toLocaleString()}
        </Text>

        <Pressable
          style={styles.editBtn}
          onPress={() =>
            router.push({ pathname: "/leads/[id]/edit", params: { id: lead.lead_id } })
          }
        >
          <Text style={styles.editBtnText}>Edit Lead</Text>
        </Pressable>
      </View>

      {actions && (
        <ActionHistoryList
          planCode={actions.plan_code}
          actionLogLimit={actions.action_log_limit}
          items={actions.items}
        />
      )}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 16, backgroundColor: theme.bg, flexGrow: 1 },
  center: { flex: 1, justifyContent: "center", alignItems: "center", backgroundColor: theme.bg },
  card: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    padding: 16,
  },
  row: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", marginBottom: 10 },
  name: { fontSize: 20, fontWeight: "700", color: theme.text, flex: 1, marginRight: 8 },
  badge: {
    backgroundColor: theme.badgeBg,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 3,
  },
  badgeText: { fontSize: 11, fontWeight: "700", color: theme.badgeText, textTransform: "uppercase" },
  field: { fontSize: 14, color: theme.text, marginTop: 6 },
  editBtn: {
    backgroundColor: theme.primary,
    borderRadius: theme.radius,
    paddingVertical: 12,
    alignItems: "center",
    marginTop: 16,
  },
  editBtnText: { color: theme.primaryText, fontSize: 15, fontWeight: "600" },
});
