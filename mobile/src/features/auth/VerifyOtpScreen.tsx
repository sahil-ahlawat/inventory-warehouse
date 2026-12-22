import { router, useLocalSearchParams } from "expo-router";
import React, { useEffect, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { apiRequest, type TokenPair } from "@/lib/api";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";

export function VerifyOtpScreen() {
  const { setSession } = useAuth();
  const params = useLocalSearchParams<{ email?: string; purpose?: string }>();
  const email = params.email ?? "";
  const purpose = params.purpose === "verify_email" ? "verify_email" : "login_otp";

  const [code, setCode] = useState("");
  const [countdown, setCountdown] = useState(60);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (countdown <= 0) return;
    const t = setTimeout(() => setCountdown((c) => c - 1), 1000);
    return () => clearTimeout(t);
  }, [countdown]);

  const onVerify = async () => {
    const trimmed = code.trim();
    if (trimmed.length !== 6) {
      Alert.alert("Invalid code", "Enter the 6-digit OTP code from your email.");
      return;
    }
    setBusy(true);
    try {
      const tokens = await apiRequest<TokenPair>("/api/v1/auth/otp/verify", {
        method: "POST",
        auth: false,
        body: { email, purpose, code: trimmed, device_name: "mobile" },
      });
      await setSession(tokens);
      router.replace("/(tabs)/leads");
    } catch (err) {
      Alert.alert("Verification failed", err instanceof Error ? err.message : "Try again");
    } finally {
      setBusy(false);
    }
  };

  const onResend = async () => {
    try {
      await apiRequest("/api/v1/auth/otp/send", {
        method: "POST",
        auth: false,
        body: { email, purpose },
      });
      setCountdown(60);
      Alert.alert("Code sent", "Check your email for a fresh 6-digit code.");
    } catch (err) {
      Alert.alert("Resend failed", err instanceof Error ? err.message : "Try again");
    }
  };

  return (
    <View style={styles.container}>
      <Text style={styles.title}>Enter Verification Code</Text>
      <Text style={styles.subtitle}>
        Sent to {email || "your email"}. Codes expire after 5 minutes.
      </Text>

      <TextInput
        style={styles.input}
        placeholder="000000"
        placeholderTextColor={theme.muted}
        keyboardType="number-pad"
        maxLength={6}
        value={code}
        onChangeText={setCode}
      />

      <Pressable style={styles.button} onPress={onVerify} disabled={busy}>
        {busy ? (
          <ActivityIndicator color={theme.primaryText} />
        ) : (
          <Text style={styles.buttonText}>Verify & Continue</Text>
        )}
      </Pressable>

      <Pressable onPress={onResend} disabled={countdown > 0} style={styles.resendBtn}>
        <Text style={[styles.resendText, countdown > 0 && { color: theme.muted }]}>
          {countdown > 0 ? `Resend code in ${countdown}s` : "Resend OTP code"}
        </Text>
      </Pressable>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1, justifyContent: "center", padding: 24, backgroundColor: theme.bg },
  title: { fontSize: 24, fontWeight: "700", color: theme.text, marginBottom: 6 },
  subtitle: { fontSize: 14, color: theme.muted, marginBottom: 24 },
  input: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    paddingHorizontal: 14,
    paddingVertical: 14,
    fontSize: 24,
    fontWeight: "700",
    letterSpacing: 8,
    textAlign: "center",
    color: theme.text,
    marginBottom: 16,
  },
  button: {
    backgroundColor: theme.primary,
    borderRadius: theme.radius,
    paddingVertical: 14,
    alignItems: "center",
  },
  buttonText: { color: theme.primaryText, fontSize: 16, fontWeight: "600" },
  resendBtn: { marginTop: 18, alignItems: "center" },
  resendText: { color: theme.primary, fontSize: 14, fontWeight: "600" },
});
