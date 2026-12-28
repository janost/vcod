// A CoD2 gametype for the stance box capture (tools/run_probe_cod2.sh with
// PROBE_GSC pointing here and SECOND=still30): client 1 holds move_probe's
// `poses` at probe_x/y/z, client 0 watches him from probe_vx/vy/vz. Every
// server frame reads what his linked box meets, logged when it changes as
// `PROBE box <level time> <bits>`: `positionWouldTelefrag` 25, 35, 45, 55, 65
// and 75 over his origin, `isTouching` of a ctf trigger with its floor 40 and
// of one with its floor 60 over the spot, and whether the lower one's thread
// heard him within the last frame.
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("kar98k_mp");
	game["state"] = "playing";
}

nothing(a, b, c, d, e, f, g, h, i, j)
{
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
	spot = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	from = (getCvarFloat("probe_vx"), getCvarFloat("probe_vy"), getCvarFloat("probe_vz"));
	if(self getEntityNumber() == 0)
	{
		self spawn(from, vectortoangles(spot - from));
		self giveWeapon("kar98k_mp");
		self setSpawnWeapon("kar98k_mp");
		return;
	}
	self spawn(spot, (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("kar98k_mp");
	self setSpawnWeapon("kar98k_mp");
	logPrint("PROBE spawned " + getTime() + " " + self getEntityNumber() + "\n");
	low = getEnt("allied_flag", "targetname");
	high = getEnt("axis_flag", "targetname");
	low.origin = spot + (0, 0, 40);
	high.origin = spot + (0, 0, 60);
	low thread heard();
	last = "";
	for(;;)
	{
		bits = "";
		for(z = 25; z < 80; z += 10)
			bits += positionWouldTelefrag(self.origin + (0, 0, z));
		bits += " " + self isTouching(low) + self isTouching(high);
		bits += " " + (low.heard > getTime() - 100);
		if(bits != last)
			logPrint("PROBE box " + getTime() + " " + bits + "\n");
		last = bits;
		wait 0.05;
	}
}

heard()
{
	self.heard = 0;
	for(;;)
	{
		self waittill("trigger", who);
		self.heard = getTime();
	}
}
