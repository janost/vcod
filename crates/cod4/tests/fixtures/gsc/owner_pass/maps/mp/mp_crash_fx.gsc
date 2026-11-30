// vcod's owner pass probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.3), loaded over the map's own effects script under an fs_game as
// the claymore probe is. The player named `shooter` throws two C4s
// (cod4_probe --class specops_mp,0 --script sticky --weapon 38), both with
// his r.ownerNum. Once both rest it traces straight down through each,
// passing nothing, the C4 itself, the other C4, the thrower and the other
// player, then down onto the thrower passing a C4, and logs each row.
// Claymores (--script plant --weapon 39, given here) have no collision a
// bulletTrace meets.
main()
{
	level thread onConnect();
}

onConnect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		if ( player.name == "shooter" )
			player thread onSpawn();
		else
			level.other = player;
	}
}

onSpawn()
{
	self endon( "disconnect" );
	self waittill( "spawned_player" );
	self giveWeapon( "claymore_mp" );
	self setWeaponAmmoClip( "claymore_mp", 2 );
	self setActionSlot( 3, "weapon", "claymore_mp" );
	self waittill( "grenade_fire", a );
	self waittill( "grenade_fire", b );
	wait 0.5;
	logPrint( "PROBE owner a " + a getEntityNumber() + " " + a.origin[0] + " " + a.origin[1] + " " + a.origin[2] + " " + a.angles[0] + " " + a.angles[1] + " " + a.angles[2] + "\n" );
	logPrint( "PROBE owner b " + b getEntityNumber() + " " + b.origin[0] + " " + b.origin[1] + " " + b.origin[2] + " " + b.angles[0] + " " + b.angles[1] + " " + b.angles[2] + "\n" );
	logPrint( "PROBE owner shooter " + self getEntityNumber() + " " + self.origin[0] + " " + self.origin[1] + " " + self.origin[2] + "\n" );
	rows( "a", a, b, self );
	rows( "b", b, a, self );
	r = bulletTrace( self.origin + ( 0, 0, 100 ), self.origin + ( 0, 0, 30 ), 1, a );
	logPrint( "PROBE owner thrower_pass_a " + entName( r["entity"], a, b, self ) + " " + r["fraction"] + "\n" );
	r = bulletTracePassed( self.origin + ( 0, 0, 100 ), self.origin + ( 0, 0, 30 ), 1, a );
	logPrint( "PROBE owner thrower_passed_a " + r + "\n" );
	logPrint( "PROBE owner done\n" );
}

entName( e, over, other, shooter )
{
	if ( !isDefined( e ) )
		return "none";
	if ( e == over )
		return "self";
	if ( e == other )
		return "other";
	if ( e == shooter )
		return "shooter";
	return "ent" + e getEntityNumber();
}

// Down through `over` from 40 above its origin, passing each entity: a
// bulletTrace to 8 below (the floor under it), then a bulletTracePassed and a
// bulletTrace to a unit above (inside the C4's collision, over the floor).
rows( name, over, other, shooter )
{
	top = over.origin + ( 0, 0, 40 );
	bottom = over.origin - ( 0, 0, 8 );
	inside = over.origin + ( 0, 0, 1 );
	passes = [];
	passes[passes.size] = "none";
	passes[passes.size] = "self";
	passes[passes.size] = "other";
	passes[passes.size] = "thrower";
	passes[passes.size] = "player";
	for ( i = 0; i < passes.size; i++ )
	{
		p = undefined;
		if ( passes[i] == "self" )
			p = over;
		else if ( passes[i] == "other" )
			p = other;
		else if ( passes[i] == "thrower" )
			p = shooter;
		else if ( passes[i] == "player" )
			p = level.other;
		r = bulletTrace( top, bottom, 0, p );
		s = bulletTrace( top, inside, 0, p );
		ok = bulletTracePassed( top, inside, 0, p );
		logPrint( "PROBE owner " + name + "_" + passes[i] + " " + entName( r["entity"], over, other, shooter ) + " " + r["fraction"] + " " + entName( s["entity"], over, other, shooter ) + " " + s["fraction"] + " " + ok + "\n" );
	}
}
