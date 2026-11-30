// vcod's claymore probe for mp_crash (docs/research/cod4-combat.md 10.2.1),
// loaded over the map's own effects script under an fs_game: retail reads a
// mod's scripts first. No default class carries a claymore, so each spawn
// of the player named `shooter` gets one with two in the clip, in action
// slot 3 as `_class.gsc`'s inventory item. No random draw.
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
	}
}

onSpawn()
{
	self endon( "disconnect" );
	for ( ;; )
	{
		self waittill( "spawned_player" );
		self giveWeapon( "claymore_mp" );
		self setWeaponAmmoClip( "claymore_mp", 2 );
		self setActionSlot( 3, "weapon", "claymore_mp" );
	}
}
