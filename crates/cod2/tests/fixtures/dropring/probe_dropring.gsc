// The drop ring (cod2-combat.md 6.3.1): every client spawns at
// probe_x/y/z facing probe_yaw holding a kar98k and a thompson. From 1 s on
// it drops `probe_drops` (4) mp40s `probe_step` (1.5) seconds apart, each
// from a spot along y off the spawn (0, 240, 40, 200, then the spawn
// again), moved there by setOrigin. Each mp40 is given in the thompson's
// slot, dropped, and the thompson given back, so both slots are full and
// no drop is walked up. Each drop logs which earlier drops are still
// defined right after it. `probe_set` sets g_maxDroppedWeapons from the
// script before the first drop.
//   PROBE_GSC=crates/cod2/tests/fixtures/dropring/probe_dropring.gsc \
//   SRV='+set g_maxDroppedWeapons 2' \
//   tools/run_probe_cod2.sh dropring mp_toujane -299 997 43 90 <out>
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::playerDamage;
	level.callbackPlayerKilled = ::playerKilled;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("kar98k_mp");
	precacheItem("thompson_mp");
	precacheItem("mp40_mp");
	game["state"] = "playing";
	logPrint("PROBE cvar start " + getCvar("g_maxDroppedWeapons") + " " + getCvarInt("g_maxDroppedWeapons") + "\n");
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.sessionstate = "playing";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	origin = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	self spawn(origin, (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("kar98k_mp");
	self giveWeapon("thompson_mp");
	self setSpawnWeapon("kar98k_mp");
	logPrint("PROBE spawned " + self.origin + "\n");
	self thread drops(origin);
}

drops(origin)
{
	self endon("disconnect");
	n = getCvarInt("probe_drops");
	if (n == 0)
		n = 4;
	step = getCvarFloat("probe_step");
	if (step == 0)
		step = 1.5;
	if (getCvar("probe_set") != "")
	{
		setCvar("g_maxDroppedWeapons", getCvar("probe_set"));
		logPrint("PROBE cvar set " + getCvar("g_maxDroppedWeapons") + " " + getCvarInt("g_maxDroppedWeapons") + "\n");
	}
	offsets = [];
	offsets[0] = 0;
	offsets[1] = 240;
	offsets[2] = 40;
	offsets[3] = 200;
	wait 1;
	items = [];
	for (k = 0; k < n; k++)
	{
		off = 0;
		if (k < offsets.size)
			off = offsets[k];
		at = origin + (0, off, 0);
		trace = bulletTrace(at + (0, 0, 32), at - (0, 0, 256), false, self);
		self setOrigin(trace["position"] + (0, 0, 0.125));
		self takeWeapon("thompson_mp");
		self giveWeapon("mp40_mp");
		items[k] = self dropItem("mp40_mp");
		self giveWeapon("thompson_mp");
		alive = "";
		for (j = 0; j < k; j++)
			alive = alive + isDefined(items[j]);
		num = -1;
		if (isDefined(items[k]))
			num = items[k] getEntityNumber();
		logPrint("PROBE drop " + k + " " + getTime() + " ent " + num + " at " + self.origin + " alive " + alive + "\n");
		wait step;
	}
	logPrint("PROBE dropring done\n");
}

nothing()
{
}

playerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, timeOffset)
{
}

playerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, timeOffset, deathAnimDuration)
{
}
