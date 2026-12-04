// The engine's, `BG_RegisterDvars`' and the game's bool dvar domains
// (cod2-protocol.md 15.4.1.1): the command line sets some off their domains;
// the gametype logs what each reads back, then sets more from the script and
// logs each read after the set. RCON then queries a dvar of each type, sets
// more off their domains, on flagged dvars and latched ones (15.4.1.2). No
// client joins.
//   COD2_HOME=<abs path, no +> SRV='<the made by line's>' RCON='<its>' \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/dvars/probe_engine_dvars.gsc
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::nothing;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
}

startGameType()
{
	game["state"] = "playing";
	reads = [];
	reads[reads.size] = "sv_maxRate";
	reads[reads.size] = "sv_maxPing";
	reads[reads.size] = "sv_timeout";
	reads[reads.size] = "sv_zombietime";
	reads[reads.size] = "sv_reconnectlimit";
	reads[reads.size] = "sv_privateClients";
	reads[reads.size] = "sv_voiceQuality";
	reads[reads.size] = "sv_kickBanTime";
	reads[reads.size] = "timescale";
	reads[reads.size] = "sv_floodProtect";
	reads[reads.size] = "jump_height";
	reads[reads.size] = "jump_stepSize";
	reads[reads.size] = "g_friendlyfireDist";
	reads[reads.size] = "g_mantleBlockTimeBuffer";
	reads[reads.size] = "g_antilag";
	for (k = 0; k < reads.size; k++)
		logPrint("PROBE cmd " + reads[k] + " " + getCvar(reads[k]) + "\n");
	set("jump_height", "500");
	set("jump_height", "60.50");
	set("player_breath_snd_delay", "3");
	set("bg_foliagesnd_slowinterval", "-1");
	set("player_dmgtimer_flinchTime", "2000");
	set("g_antilag", "5");
	set("g_antilag", "0.5");
	set("g_allowVote", "-3");
	set("g_deadChat", "abc");
	set("voice_localEcho", "2");
	set("sv_floodProtect", "2");
	set("sv_maxRate", "25001");
	set("sv_kickBanTime", "-1");
	set("sv_voiceQuality", "07");
	logPrint("PROBE done\n");
}

set(name, value)
{
	setCvar(name, value);
	logPrint("PROBE set " + name + " " + value + " " + getCvar(name) + "\n");
}
