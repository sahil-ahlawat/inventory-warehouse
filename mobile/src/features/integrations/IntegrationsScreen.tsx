import * as Clipboard from "expo-clipboard";
import React, { useCallback, useEffect, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  View,
} from "react-native";
import { apiRequest } from "@/lib/api";
import { theme } from "@/lib/config";

const PLATFORMS = [
  { key: "generic", label: "Generic Webhook", hint: "Zapier, Make, n8n, Typeform, Tally" },
  { key: "wordpress", label: "WordPress", hint: "WPForms, Elementor, CF7, Gravity Forms" },
  { key: "meta", label: "Meta Lead Ads", hint: "Facebook & Instagram Instant Forms" },
  { key: "hubspot", label: "HubSpot", hint: "CRM Contact & Deal Webhooks" },
  { key: "zoho", label: "Zoho CRM", hint: "Zoho Lead Webhook Rules" },
  { key: "salesforce", label: "Salesforce", hint: "Outbound / Webhook Lead Sync" },
  { key: "google_ads", label: "Google Ads", hint: "Lead Form Extension Webhooks" },
] as const;

interface Integration {
  id: string;
  platform: string;
  name: string;
  enabled: boolean;
  webhook_url: string;
}

export function IntegrationsScreen() {
  const [items, setItems] = useState<Integration[]>([]);
  const [loading, setLoading] = useState(true);
  const [latestSecret, setLatestSecret] = useState<{ id: string; secret: string } | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const data = await apiRequest<Integration[]>("/api/v1/integrations");
      setItems(data);
    } catch (err) {
      Alert.alert("Could not load integrations", err instanceof Error ? err.message : "Error");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const onCreate = async (platform: string, label: string) => {
    try {
      const res = await apiRequest<{ secret: string; integration: Integration }>(
        "/api/v1/integrations",
        { method: "POST", body: { platform, name: `${label} Webhook` } },
      );
      setLatestSecret({ id: res.integration.id, secret: res.secret });
      await load();
    } catch (err) {
      Alert.alert("Create failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onToggle = async (item: Integration) => {
    try {
      await apiRequest(`/api/v1/integrations/${item.id}`, {
        method: "PATCH",
        body: { enabled: !item.enabled },
      });
      await load();
    } catch (err) {
      Alert.alert("Update failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onRotate = async (id: string) => {
    try {
      const res = await apiRequest<{ id: string; secret: string }>(
        `/api/v1/integrations/${id}/rotate-secret`,
        { method: "POST" },
      );
      setLatestSecret(res);
      Alert.alert("Secret rotated", "Copy the new secret shown on the card.");
    } catch (err) {
      Alert.alert("Rotate failed", err instanceof Error ? err.message : "Error");
    }
  };

  if (loading) {
    return (
      <View style={styles.center}>
        <ActivityIndicator color={theme.primary} />
      </View>
    );
  }

  return (
    <ScrollView contentContainerStyle={styles.container}>
      <Text style={styles.title}>Integrations</Text>
      <Text style={styles.subtitle}>Connect all 7 lead sources via one webhook endpoint.</Text>

      {PLATFORMS.map((p) => {
        const existing = items.find((i) => i.platform === p.key);
        const secretMatch = existing && latestSecret?.id === existing.id ? latestSecret.secret : null;

        return (
          <View key={p.key} style={styles.card}>
            <View style={styles.row}>
              <View style={{ flex: 1 }}>
                <Text style={styles.name}>{p.label}</Text>
                <Text style={styles.hint}>{p.hint}</Text>
              </View>
              {existing ? (
                <Switch value={existing.enabled} onValueChange={() => onToggle(existing)} />
              ) : (
                <Pressable style={styles.connectBtn} onPress={() => onCreate(p.key, p.label)}>
                  <Text style={styles.connectText}>Enable</Text>
                </Pressable>
              )}
            </View>

            {existing && (
              <View style={styles.details}>
                <Text style={styles.url} selectable numberOfLines={2}>
                  {existing.webhook_url}
                </Text>
                <View style={styles.actions}>
                  <Pressable
                    onPress={async () => {
                      await Clipboard.setStringAsync(existing.webhook_url);
                      Alert.alert("Copied", "Webhook URL copied.");
                    }}
                  >
                    <Text style={styles.link}>Copy URL</Text>
                  </Pressable>
                  <Pressable onPress={() => onRotate(existing.id)}>
                    <Text style={styles.link}>Rotate Secret</Text>
                  </Pressable>
                </View>

                {secretMatch && (
                  <View style={styles.secretBox}>
                    <Text style={styles.secretLabel}>Secret (copy now):</Text>
                    <Text style={styles.secretVal} selectable>{secretMatch}</Text>
                    <Pressable
                      onPress={async () => {
                        await Clipboard.setStringAsync(secretMatch);
                        Alert.alert("Copied", "Secret copied.");
                      }}
                    >
                      <Text style={styles.link}>Copy Secret</Text>
                    </Pressable>
                  </View>
                )}
              </View>
            )}
          </View>
        );
      })}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 16, backgroundColor: theme.bg, flexGrow: 1 },
  center: { flex: 1, justifyContent: "center", alignItems: "center", backgroundColor: theme.bg },
  title: { fontSize: 24, fontWeight: "700", color: theme.text },
  subtitle: { fontSize: 13, color: theme.muted, marginBottom: 14, marginTop: 2 },
  card: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    padding: 14,
    marginBottom: 10,
  },
  row: { flexDirection: "row", alignItems: "center", gap: 10 },
  name: { fontSize: 16, fontWeight: "700", color: theme.text },
  hint: { fontSize: 12, color: theme.muted, marginTop: 2 },
  connectBtn: {
    backgroundColor: theme.primary,
    borderRadius: 8,
    paddingHorizontal: 14,
    paddingVertical: 8,
  },
  connectText: { color: theme.primaryText, fontWeight: "600", fontSize: 13 },
  details: { marginTop: 10, borderTopWidth: 1, borderTopColor: theme.border, paddingTop: 10 },
  url: { fontSize: 12, fontFamily: "monospace", color: theme.text, marginBottom: 8 },
  actions: { flexDirection: "row", gap: 18 },
  link: { color: theme.primary, fontSize: 13, fontWeight: "600" },
  secretBox: { backgroundColor: "#FEF3C7", borderRadius: 8, padding: 10, marginTop: 10 },
  secretLabel: { fontSize: 12, fontWeight: "700", color: "#92400E" },
  secretVal: { fontSize: 12, fontFamily: "monospace", color: theme.text, marginVertical: 4 },
});
