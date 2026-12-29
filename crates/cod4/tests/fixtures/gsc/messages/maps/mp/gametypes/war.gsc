// The bytes each message builtin packs its arguments into (cod4-gsc.md 5). Each case is a thread of
// its own, so a refused argument ends that case alone. The client's `server command` lines are the
// measurement; `setText`'s and `setHintString`'s strings arrive as configstrings (`d`).
//   DEVELOPER=0 COD4_HOME=<fresh abs path, no +> CLIENT='<cod4_probe> 127.0.0.1:$PORT <out> --secs 15' \
//   tools/run_probe_cod4_gsc.sh crates/cod4/tests/fixtures/gsc/messages/maps/mp/gametypes/war.gsc
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::connected;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread ready();
}

cb() {}

ready()
{
	wait 1;
	logPrint("PROBE ready done\n");
}

connected()
{
	logPrint("PROBE connect " + self.sessionteam + " " + self.sessionstate + "\n");
	self waittill("begin");
	logPrint("PROBE begin " + self.sessionteam + " " + self.sessionstate + "\n");
	wait 1;
	for (i = 1; i <= 30; i++)
	{
		self thread run(i);
		wait 0.1;
	}
}

run(i)
{
	switch (i)
	{
	case 1: iPrintLn(&"PROBE_1", 1, 2); break;
	case 2: iPrintLn(&"PROBE_2", 1, 2, 3); break;
	case 3: iPrintLn(&"PROBE_3", "one", "two"); break;
	case 4: iPrintLn(&"PROBE_4", "", "two"); break;
	case 5: iPrintLn(&"PROBE_5", self, 5); break;
	case 6: iPrintLn(&"PROBE_6", 1, &"PROBE_6B", 2, 3); break;
	case 7: iPrintLn(7, 8, 9); break;
	case 8: iPrintLn("eight", "nine", self); break;
	case 9: iPrintLn(&"PROBE_9", 1.5, (1, 2, 3)); break;
	case 10: iPrintLnBold(&"PROBE_10", 1, 2); break;
	case 11: self iPrintLn(&"PROBE_11", 1, 2); break;
	case 12: self iPrintLnBold(&"PROBE_12", 1, 2); break;
	case 13: self setClientDvar("ui_probe_13", &"PROBE_13", 1, 2); break;
	case 14: self setClientDvar("ui_probe_14", "one", 1, 2); break;
	case 15: self setClientDvar("ui_probe_15", self); break;
	case 16: self setClientDvars("ui_probe_16", &"PROBE_16", "ui_probe_16b", 2); break;
	case 17: text(&"PROBE_17"); break;
	case 18: text("eighteen b"); break;
	case 19: text(19); break;
	case 20: text(self); break;
	case 21: h = newHudElem(); h setText(&"PROBE_21", 1, 2); break;
	case 22: t = spawn("trigger_radius", (0, 0, 0), 0, 64, 64); t setHintString(&"PROBE_22", 1, 2); break;
	case 23: self sayAll(&"PROBE_23", 1, 2); break;
	case 24: announcement(&"PROBE_24", 1, 2); break;
	case 25: clientAnnouncement(self, &"PROBE_25", 1, 2); break;
	case 26: iPrintLn(&"PROBE_26", self, self); break;
	case 27: iPrintLn(&"PROBE_27", 0, 0); break;
	case 28: setDvar("probe_28", &"PROBE_28"); iPrintLn(getDvar("probe_28")); break;
	case 29: iPrintLn(&"PROBE_29", undefined, 2); break;
	case 30: iPrintLn(&"PROBE_30"); break;
	}
}

text(v)
{
	h = newHudElem();
	h setText(v);
}
