import { Redirect } from "expo-router";
import React from "react";
import { ActivityIndicator, View } from "react-native";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";

export default function Index() {
  const { loading, me } = useAuth();
  if (loading) {
    return (
      <View style={{ flex: 1, justifyContent: "center", alignItems: "center", backgroundColor: theme.bg }}>
        <ActivityIndicator color={theme.primary} />
      </View>
    );
  }
  return <Redirect href={me ? "/(tabs)/leads" : "/(auth)/login"} />;
}
