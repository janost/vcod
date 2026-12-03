// The game's dvar domains (cod2-protocol.md 15.4.1): the command line sets
// some of `G_InitGame`'s int and float dvars off their domains before the
// game registers them; the gametype logs what each reads back, then sets
// more from the script, some off the domain and some on it, and logs each
// read after the set. No client joins.
//   COD2_HOME=<abs path, no +> SRV='+set g_dropForwardSpeed 2000 +set g_dropUpSpeedRand 7.50 +set g_voteAbstainWeight -1 +set g_playerCollisionEjectSpeed 40000 +set g_useholdtime -5 +set g_gravity 0' \
//   tools/run_probe_cod2_gsc.sh crates/cod2/tests/fixtures/dvars/probe_dvars.gsc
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
	reads[reads.size] = "g_dropForwardSpeed";
	reads[reads.size] = "g_dropUpSpeedRand";
	reads[reads.size] = "g_voteAbstainWeight";
	reads[reads.size] = "g_playerCollisionEjectSpeed";
	reads[reads.size] = "g_useholdtime";
	reads[reads.size] = "g_gravity";
	reads[reads.size] = "g_maxDroppedWeapons";
	for (k = 0; k < reads.size; k++)
		logPrint("PROBE cmd " + reads[k] + " " + getCvar(reads[k]) + "\n");
	set("g_dropForwardSpeed", "5000");
	set("g_dropUpSpeedBase", "-0.5");
	set("g_friendlyfireDist", "15001");
	set("player_meleeRange", "64.5");
	set("g_gravity", "0.5");
	set("g_clonePlayerMaxVelocity", "-1");
	set("g_voteAbstainWeight", "0.25");
	set("g_useholdtime", "-1");
	set("g_mantleBlockTimeBuffer", "60001");
	set("g_mantleBlockTimeBuffer", "07");
	set("g_voiceChatTalkingDuration", "10001");
	set("g_playerCollisionEjectSpeed", "2.9");
	logPrint("PROBE done\n");
}

set(name, value)
{
	setCvar(name, value);
	logPrint("PROBE set " + name + " " + value + " " + getCvar(name) + "\n");
}
