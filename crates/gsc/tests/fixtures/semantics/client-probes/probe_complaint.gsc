//	The teamkill complaint `allowComplaint` opens and `vote` answers, for
//	docs/research/cod11-votes.md section 3. Two plain `--net-probe` clients,
//	both axis: slot 0 is the offender, slot 1 the victim, whose window on
//	slot 0 the script opens every five seconds; `probe_players 3` adds a
//	second victim, slot 2, whose window opens beside slot 1's.
//
//	Run: PROBE_SECS=50, mp_carentan. The offender, --probe-name Able
//	--probe-secs 38; 2 s later the victim, --probe-name Baker --probe-secs 36
//	with --probe-say "<s>:vote yes" at 2.5, 6, 10, 15, 20 and 26 and
//	"5.0:vote no". For an offender who leaves with a window open on him: Able
//	--probe-secs 17, Baker's yes at 10 and 18 only. Under +set probe_players
//	3 (UO: mp_uo_carentan): Able --probe-secs 10, then a second apart Baker
//	and Charlie, --probe-secs 25, yes at 13 and no at 15.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

Callback_StartGameType()
{
	level.joined = 0;
	level.players = [];
}

Callback_PlayerConnect()
{
	self waittill("begin");
	n = self getEntityNumber();
	self.sessionteam = "axis";
	spawns = getentarray("mp_teamdeathmatch_spawn", "classname");
	sp = spawns[n];
	self.sessionstate = "playing";
	self.maxhealth = 100;
	self.health = 100;
	self spawn(sp.origin, sp.angles);
	logPrint("PROBE begin " + n + "\n");
	level.players[n] = self;
	level.joined++;
	if(n >= 1)
		self thread complain();
}

complain()
{
	want = getCvarInt("probe_players");
	if(want < 2)
		want = 2;
	while(level.joined < want)
		wait 0.5;
	wait 2;
	self allowComplaint(self);
	logPrint("PROBE self\n");
	wait 1;
	for(i = 0; i < 6; i++)
	{
		if(isDefined(level.players[0]))
		{
			self allowComplaint(level.players[0]);
			logPrint("PROBE open " + i + " at " + getTime() + "\n");
		}
		wait 5;
	}
	logPrint("PROBE done\n");
}

Callback_PlayerDisconnect()
{
	n = self getEntityNumber();
	level.players[n] = undefined;
	logPrint("PROBE disconnect " + n + " at " + getTime() + "\n");
}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
