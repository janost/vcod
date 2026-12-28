//	Forms that released mods use: a `wait` and a `thread` call as a clause of
//	a `for`, the compound assignments, the shifts and `~`. The same lines on
//	all five games. Run by tools/run_probe.sh.

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;

	maps\mp\gametypes\_callbacksetup::SetupCallbacks();

	level.woke = 0;
	level.bumps = 0;
	thread wake();
	n = 0;
	for (;!level.woke;wait 0.05)
		n++;
	logPrint("PROBE step_wait " + (n > 1) + "\n");

	level.woke = 0;
	thread wake();
	for (wait 0.5;;)
		break;
	logPrint("PROBE init_wait " + level.woke + "\n");

	for (thread bump();level.bumps < 4;thread bump())
		logPrint("PROBE thread_clause " + level.bumps + "\n");

	x = 13;
	x += 3;
	logPrint("PROBE add " + x + "\n");
	x -= 5;
	logPrint("PROBE sub " + x + "\n");
	x *= 7;
	logPrint("PROBE mul " + x + "\n");
	x %= 2 + 48;
	logPrint("PROBE mod " + x + "\n");
	x &= 26;
	logPrint("PROBE and " + x + "\n");
	x |= 5;
	logPrint("PROBE or " + x + "\n");
	x ^= 7;
	logPrint("PROBE xor " + x + "\n");
	x <<= 3;
	logPrint("PROBE shl " + x + "\n");
	x >>= 2;
	logPrint("PROBE shr " + x + "\n");
	level.a["k"]["l"] = 13;
	level.a["k"]["l"] %= 5;
	logPrint("PROBE mod_index " + level.a["k"]["l"] + "\n");

	n = 33;
	logPrint("PROBE shl_wraps " + (2 << n) + "\n");
	n = -8;
	logPrint("PROBE shr_signed " + (n >> 1) + "\n");
	logPrint("PROBE shl_after_add " + (1 + 1 << 2) + "\n");
	logPrint("PROBE shl_before_and " + (1 << 2 & 4) + "\n");
	logPrint("PROBE shl_before_less " + (1 << 2 < 5) + "\n");
	logPrint("PROBE not " + (~n + 1) + "\n");
	logPrint("PROBE not_not " + ~~n + "\n");
	logPrint("PROBE not_index " + ~level.a["k"]["l"] + "\n");
	logPrint("PROBE done\n");
}

wake()
{
	wait 0.2;
	level.woke = 1;
}

bump()
{
	level.bumps++;
}

Callback_StartGameType() {}

Callback_PlayerConnect() {}
Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
